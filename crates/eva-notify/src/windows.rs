//! Windows: a notification under Eva's own name and icon. PowerShell only hands it to Windows.
use crate::Notice;

/// The words and the page travel as variables, and the XML is put together by Windows itself,
/// so nothing in them can become a command or markup. Windows shows the name and icon that
/// eva-tray and the installer registered for `Eva.Workspace`. Without them it would show
/// nothing at all, so then the notification comes under the name of PowerShell, without a page.
const SCRIPT: &str = "$ErrorActionPreference='Stop'\n\
[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime] | Out-Null\n\
$x=[Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent('ToastText02')\n\
$t=$x.GetElementsByTagName('text')\n\
$t.Item(0).AppendChild($x.CreateTextNode($env:EVA_NOTICE_TITLE)) | Out-Null\n\
$t.Item(1).AppendChild($x.CreateTextNode($env:EVA_NOTICE_TEXT)) | Out-Null\n\
$id='{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe'\n\
if (Test-Path 'HKCU:\\Software\\Classes\\AppUserModelId\\Eva.Workspace') {\n\
$id='Eva.Workspace'\n\
if ($env:EVA_NOTICE_PAGE) {\n\
$x.DocumentElement.SetAttribute('activationType','protocol')\n\
$x.DocumentElement.SetAttribute('launch',$env:EVA_NOTICE_PAGE)\n\
}\n\
}\n\
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($id).Show([Windows.UI.Notifications.ToastNotification]::new($x))";

/// `http://127.0.0.1:4310/#/routines` becomes `eva:#/routines`. Windows gives that to eva-tray,
/// which knows where Eva listens. Empty when the link leads to no page.
fn page(link: &str) -> String {
    link.split_once("/#/").map_or(String::new(), |(_, page)| format!("eva:#/{page}"))
}

/// XML has no way to write these two, and one of them would stop the whole notification.
fn writable(text: String) -> String {
    text.replace(['\u{fffe}', '\u{ffff}'], "")
}

pub(crate) fn notice(title: String, text: String, link: &str) -> Notice {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    Notice {
        program: format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe"),
        args: ["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", SCRIPT].map(String::from).into(),
        env: vec![
            ("EVA_NOTICE_TITLE", writable(title)),
            ("EVA_NOTICE_TEXT", writable(text)),
            ("EVA_NOTICE_PAGE", page(link)),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_carries_the_page_and_nothing_else() {
        let n = notice("Eva".into(), "<b>Done</b> & \"quoted\"".into(), "http://127.0.0.1:4310/#/routines?routine=r-1");
        let value = |key: &str| n.env.iter().find(|(k, _)| *k == key).unwrap().1.clone();
        assert_eq!(value("EVA_NOTICE_PAGE"), "eva:#/routines?routine=r-1");
        // Windows writes the words into the XML as text, so they arrive as they are.
        assert_eq!(value("EVA_NOTICE_TEXT"), "<b>Done</b> & \"quoted\"");
        assert!(SCRIPT.contains("CreateTextNode($env:EVA_NOTICE_TEXT)") && !SCRIPT.contains("LoadXml"));
        for no_page in ["", "http://127.0.0.1:4310/", "http://127.0.0.1:4310/#pair=abc"] {
            assert_eq!(page(no_page), "", "{no_page}");
        }
        assert_eq!(writable("a\u{ffff}b\u{fffe}".into()), "ab");
    }
}
