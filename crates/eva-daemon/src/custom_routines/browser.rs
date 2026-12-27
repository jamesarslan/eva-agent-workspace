//! Whose browser a routine reads its websites in, and who may decide it.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Browser {
    /// The agent's own browser with the sign-ins made there.
    #[default]
    Own,
    /// The person's Chrome. Only they can choose it, for these websites.
    MyChrome,
    /// They ended it for this routine. It waits for a new choice and never picks one itself.
    Ended,
}

impl Browser {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::MyChrome => "my_chrome",
            Self::Ended => "ended",
        }
    }
    /// An unknown word must never open a browser that nobody chose.
    pub(super) fn parse(saved: &str) -> Self {
        match saved {
            "" | "own" => Self::Own,
            "my_chrome" => Self::MyChrome,
            _ => Self::Ended,
        }
    }
}

const ASK_AGAIN: &str =
    "This routine reads in your Chrome. To let it read other websites there, change it in Eva on the computer that runs it.";
const NOT_HERE: &str = "Only you can let a routine read in your Chrome, in Eva on the computer that runs it.";
const NO_SITES: &str = "List the websites this routine may read in your Chrome.";

/// Keep what is saved when a change does not name a browser. An earlier yes counts for the same
/// agent and the same websites, or fewer of them.
pub(super) fn keep(input: &mut RoutineInput, saved: &CustomRoutineRecord) -> Result<(), ValidationError> {
    if input.browser.is_some() {
        return Ok(());
    }
    if input.sites.as_ref().is_some_and(Vec::is_empty) {
        // With no website left there is nothing to read anywhere, and nothing to wait for.
        input.browser = Some(Browser::Own);
        return Ok(());
    }
    input.browser = Some(saved.browser);
    if saved.browser == Browser::MyChrome {
        let other_agent = input.agent.as_deref().is_none_or(|agent| agent.trim() != saved.agent);
        let new_site = |site: &String| site_host(site).is_none_or(|host| !saved.sites.contains(&host));
        if other_agent || input.sites.iter().flatten().any(new_site) {
            return Err(ValidationError::new("sites", ASK_AGAIN));
        }
        input.chosen_here = true;
    }
    Ok(())
}

pub(super) fn check(input: &RoutineInput, sites: &[String]) -> Result<Browser, ValidationError> {
    let browser = input.browser.unwrap_or_default();
    if browser == Browser::MyChrome && !input.chosen_here {
        return Err(ValidationError::new("browser", NOT_HERE));
    }
    if browser == Browser::MyChrome && sites.is_empty() {
        return Err(ValidationError::new("sites", NO_SITES));
    }
    Ok(browser)
}

/// Whether a time of this routine has come while it waits for the person's Chrome.
fn held_back(db: &EvaDb, rec: &CustomRoutineRecord, clock: &dyn RoutineClock) -> bool {
    let since = |raw: &str| DateTime::parse_from_rfc3339(raw).ok().map(|at| at.with_timezone(&Utc));
    if rec.schedule.kind == ScheduleKind::EveryHours {
        return hours_due(db, rec).is_some_and(|due| clock.now_utc() >= due);
    }
    let Some((slot, key)) = days::latest(clock, &rec.schedule) else { return false };
    let today = slot.date_naive() == clock.now_local().date_naive() || rec.schedule.kind == ScheduleKind::Once;
    today && since(&rec.updated_at).is_none_or(|saved| slot.with_timezone(&Utc) >= saved) && !slot_has_run(db, &rec.id, &key)
}

/// Tell the person once that a routine whose time has come waits for their Chrome.
pub(super) fn tell_once(cfg: &EvaConfig, db: &EvaDb, rec: &CustomRoutineRecord, need: Need, clock: &dyn RoutineClock) {
    if held_back(db, rec, clock) && db.chrome.first_notice(&rec.id) {
        let text = format!("Waits for {}.", need.waits());
        db.append_audit("eva-routines", "routine_notice", &format!("routine={} {} {text}", rec.id, rec.name));
        routines::desktop_notice(cfg, &rec.name, &format!("{text} Open Eva to go on."), &routines::page_of(&rec.id));
    }
}
