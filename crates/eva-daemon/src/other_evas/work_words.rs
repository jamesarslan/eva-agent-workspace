//! The words for work on another computer, once for the web page and the agents. Everything that
//! came from there is one of a few known codes.
use eva_machines::other_eva::work::No;

/// `place` is the computer that said no.
pub(super) fn refusal(no: No, place: &str) -> String {
    match no {
        No::Gone => format!("That is no longer on {place}. Look again to see what is there."),
        No::StillOpen => format!("This session is still open in another program on {place}. Go on there, or start a new session."),
        No::Busy => format!("This session is busy on {place} now. Wait for it, then try again."),
        No::NoProgram => format!("This program is not installed on {place}, or Eva cannot start it there."),
        No::NoModel => format!("That model, account or effort is unavailable on {place}. Refresh the models and choose again."),
        No::Sandbox => format!("Eva Native cannot work in this project on {place}, because it works only in the sandbox there. Choose another program or another project."),
        No::NoSandbox => format!("This project works only in the sandbox on {place}, and that computer has none. On Linux it needs Bubblewrap."),
        No::NoFolder => format!("There is no such folder in the home folder on {place}."),
        No::Changed => format!("The question on {place} was for another command, or is too old. Run the command again."),
        No::NotShown => format!("Eva cannot show all of this step here. To allow it, open its session on {place}."),
        No::Review => format!("The apps of this chat changed on {place}. Open the chat there once and send a message."),
        No::OldChat => format!("This chat is from before Eva kept which model answers it. Send one message in it on {place}. After that it also goes on from here."),
        No::NoAnswerer => format!("The model or the sign-in of this chat cannot answer on {place} now. Look there under Settings, Models."),
        No::Failed => format!("Eva could not do that on {place}. Look at that Eva to see why."),
    }
}
