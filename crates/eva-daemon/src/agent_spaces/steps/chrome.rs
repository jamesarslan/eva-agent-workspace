//! The steps of a routine that reads in the person's own Chrome: Chrome itself, and each site
//! that has to be signed in there. The buttons for them run only when the person presses one.
use super::*;
use crate::agent_screen::sites;
use crate::my_chrome::{self, Tabs};
use std::sync::Arc;

const LEFT_OPEN: &str = "Its tab is open in your Chrome. Sign in there, then press Open and check.";

/// Said of a site that nobody named for a sign-in.
const OPENS: &str = "It opens without asking for a sign-in.";

/// Whether the person has to be signed in to this site, as far as Eva knows.
fn wants_sign_in(step: &Step) -> bool {
    step.kind == Kind::SignIn || step.kind == Kind::ChromeSite && (step.state != Status::Done || step.note.is_empty())
}

/// Keep the steps of a routine in line with the browser that was chosen for it.
pub(crate) fn browser_chosen(db: &EvaDb, rec: &CustomRoutineRecord) -> Result<(), String> {
    if rec.browser == Browser::Own {
        let sql = "DELETE FROM setup_steps WHERE routine=?1 AND kind IN('chrome','chrome_site')";
        return db.open_conn()?.execute(sql, [&rec.id]).map(|_| ()).map_err(|_| STORE.into());
    }
    // It can have another agent now.
    let sql = "UPDATE setup_steps SET agent=?2 WHERE routine=?1 AND agent<>?2";
    db.open_conn()?.execute(sql, [&rec.id, &rec.agent]).map_err(|_| STORE)?;
    save(db, rec, Some(if rec.browser == Browser::Ended { Need::Choose } else { Need::Connect }))
}

/// Look whether this routine can read in the person's Chrome now, and note what is missing.
/// `None` when it can, and for every routine that does not read there.
pub(crate) fn settle(db: &EvaDb, loader: Option<&dyn PluginLoader>, rec: &CustomRoutineRecord) -> Option<Need> {
    let need = match rec.browser {
        Browser::Own => return None,
        Browser::Ended => Some(Need::Choose),
        Browser::MyChrome => loader.map_or(Some(Need::Share), |loader| db.chrome.ready(loader).err()),
    };
    let _ = save(db, rec, need);
    need
}

fn save(db: &EvaDb, rec: &CustomRoutineRecord, need: Option<Need>) -> Result<(), String> {
    let (state, note) = need.map_or(("done", ""), |need| ("open", need.code()));
    db.open_conn()?
        .execute(
            "INSERT INTO setup_steps VALUES(?1,?2,'chrome','',?3,?4,?5) ON CONFLICT DO UPDATE
             SET state=excluded.state,note=excluded.note,changed=excluded.changed WHERE state<>excluded.state OR note<>excluded.note",
            params![rec.agent, rec.id, state, note, now()],
        )
        .map(|_| ())
        .map_err(|_| STORE.into())
}

/// The person chose a browser for a routine, or ended reading in Chrome.
pub(crate) fn choose(db: &EvaDb, loader: &Arc<dyn PluginLoader>, id: &str, browser: Browser, actor: &str) -> Result<(), String> {
    let rec = custom_routines::get_record(db, id)?.ok_or("This routine was deleted.")?;
    if browser == Browser::Ended {
        custom_routines::end_chrome(db, id)?;
    } else {
        // The sites that need a sign-in are the same in both.
        let asked: Vec<String> = of_routine(db, &rec).into_iter().filter(wants_sign_in).map(|s| s.what).collect();
        if browser == Browser::Own {
            allow_sign_in(db, &rec.agent)?;
        }
        custom_routines::choose_browser(db, &rec, browser, Arc::clone(loader), actor)?;
        let (place, kind) = if browser == Browser::Own { ("", Kind::SignIn) } else { (id, Kind::ChromeSite) };
        need(db, &rec.agent, place, kind.as_str(), &asked)?;
    }
    db.append_audit(actor, "routine_browser", &format!("id={id} browser={}", json!(browser).as_str().unwrap_or("")));
    Ok(())
}

/// The same for every routine that reads there, after a button changed something.
pub(super) fn settle_all(db: &EvaDb, loader: Option<&dyn PluginLoader>) {
    for rec in custom_routines::list_records(db).unwrap_or_default() {
        settle(db, loader, &rec);
    }
}

/// Open the websites of a routine in Chrome and see whether they still ask for a sign-in. A site
/// that needs the person stays open in front of them.
pub(crate) fn check_sites(db: &EvaDb, loader: &Arc<dyn PluginLoader>, id: &str) -> Result<(), String> {
    let rec = custom_routines::get_record(db, id)?.ok_or("This routine was deleted.")?;
    if rec.browser != Browser::MyChrome {
        return Err("This routine does not read in your Chrome.".into());
    }
    db.chrome.connect(loader)?;
    let tabs = Tabs::for_routine(db, loader, id)?;
    // Slack shows its messages on its second address.
    let address = |site: &String| {
        let slack = site == "slack.com";
        format!("https://{}/", if slack { "app.slack.com" } else { site })
    };
    let wanted: Vec<(String, String)> = sign_ins(&rec.sites).iter().map(|site| (site.clone(), address(site))).collect();
    let seen = my_chrome::check(&tabs, &wanted);
    let asked: Vec<String> = of_routine(db, &rec).into_iter().filter(wants_sign_in).map(|s| s.what).collect();
    need(db, &rec.agent, id, Kind::ChromeSite.as_str(), &sign_ins(&rec.sites))?;
    let c = db.open_conn()?;
    for ((site, _), (state, why)) in wanted.iter().zip(seen) {
        let (state, note) = match state {
            sites::SIGNED_IN => ("done", if asked.contains(site) { String::new() } else { OPENS.to_owned() }),
            sites::ASKS => ("open", format!("{STILL_ASKS} {LEFT_OPEN}")),
            // As with the agent's own browser, this does not hold the schedule back.
            _ => ("done", format!("{UNSURE} {why}").trim_end().to_owned()),
        };
        c.execute(
            "UPDATE setup_steps SET state=?3,note=?4,changed=?5 WHERE routine=?1 AND kind='chrome_site' AND what=?2",
            params![id, site, state, note, now()],
        )
        .map_err(|_| STORE)?;
    }
    Ok(())
}
