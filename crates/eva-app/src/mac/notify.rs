//! Notifications. macOS counts them to the app because this program is part of it, whoever starts it.
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use eva_app::home::APP_ID;
use eva_app::notice::{self, Notice};
use objc2::{msg_send, runtime::Bool};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSDictionary, NSError, NSSet, NSString, NSURL};
use objc2_user_notifications::*;

/// The key under which a notification carries the page that a click opens.
pub const LINK: &str = "link";
const KIND: &str = "eva";
const WAIT: Duration = Duration::from_secs(10);

fn center() -> objc2::rc::Retained<UNUserNotificationCenter> {
    UNUserNotificationCenter::currentNotificationCenter()
}

fn status() -> Result<UNAuthorizationStatus, String> {
    let (send, got) = mpsc::channel();
    let answer = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: macOS hands over a valid object for the length of this call.
        let _ = send.send(unsafe { settings.as_ref() }.authorizationStatus());
    });
    center().getNotificationSettingsWithCompletionHandler(&answer);
    got.recv_timeout(WAIT).map_err(|_| "macOS did not say whether Eva may show notifications.".into())
}

fn request(options: UNAuthorizationOptions, wait: Duration) -> bool {
    let (send, got) = mpsc::channel();
    let answer = RcBlock::new(move |granted: Bool, _: *mut NSError| {
        let _ = send.send(granted.as_bool());
    });
    center().requestAuthorizationWithOptions_completionHandler(options, &answer);
    got.recv_timeout(wait).unwrap_or(false)
}

/// In the words that `eva-permissions` reads.
pub fn state() -> Result<&'static str, String> {
    Ok(match status()? {
        UNAuthorizationStatus::Authorized => "on",
        UNAuthorizationStatus::Denied => "off",
        // Quiet delivery that nobody was asked about is not a yes yet.
        _ => "not_asked",
    })
}

/// Let macOS ask the person. After a no only System Settings can change it.
pub fn ask(id: &str) -> Result<(), String> {
    if status()? == UNAuthorizationStatus::Denied {
        let page = format!("x-apple.systempreferences:com.apple.Notifications-Settings.extension?id={id}");
        let url = NSURL::URLWithString(&NSString::from_str(&page));
        let opened = url.is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url));
        return opened.then_some(()).ok_or_else(|| "Open System Settings and allow notifications for Eva.".into());
    }
    request(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound | UNAuthorizationOptions::Badge, Duration::from_secs(85))
        .then_some(()).ok_or_else(|| "Notifications stay off.".into())
}

/// The one button that a notification has. Deciding happens in Eva.
pub fn offer_open() {
    let open = UNNotificationAction::actionWithIdentifier_title_options(
        &NSString::from_str("open"), &NSString::from_str("Open"), UNNotificationActionOptions::Foreground,
    );
    let kind = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str(KIND), &NSArray::from_retained_slice(&[open]), &NSArray::new(), UNNotificationCategoryOptions::empty(),
    );
    center().setNotificationCategories(&NSSet::from_retained_slice(&[kind]));
}

pub fn post(id: &str, input: &str) -> Result<String, String> {
    let said = Notice::read(input)?;
    let data = std::env::var_os("EVA_HOME").map(PathBuf::from);
    if data.is_some_and(|data| notice::paused_until(&data, notice::now()).is_some()) {
        return Ok("paused".into());
    }
    match status()? {
        UNAuthorizationStatus::Denied => return Ok("off".into()),
        // A copy for tests delivers quietly, which macOS allows without a question.
        UNAuthorizationStatus::NotDetermined if id != APP_ID => {
            request(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Provisional, WAIT);
        }
        UNAuthorizationStatus::NotDetermined => return Ok("not asked yet".into()),
        _ => {}
    }
    offer_open();
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&said.title));
    content.setBody(&NSString::from_str(&said.text));
    content.setCategoryIdentifier(&NSString::from_str(KIND));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    let link = NSDictionary::from_retained_objects(&[&*NSString::from_str(LINK)], &[NSString::from_str(&said.link)]);
    // SAFETY: a dictionary of strings is a property list, which is what `userInfo` takes.
    let () = unsafe { msg_send![&*content, setUserInfo: &*link] };
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&said.id()), &content, None);
    let (send, got) = mpsc::channel();
    let answer = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: null, or a valid object for the length of this call.
        let _ = send.send(unsafe { error.as_ref() }.map(|error| error.localizedDescription().to_string()));
    });
    center().addNotificationRequest_withCompletionHandler(&request, Some(&answer));
    match got.recv_timeout(WAIT) {
        Ok(None) => Ok("shown".into()),
        Ok(Some(error)) => Err(error),
        Err(_) => Err("macOS did not take the notification.".into()),
    }
}
