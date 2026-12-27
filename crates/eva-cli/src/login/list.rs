//! The one list: what is there already comes first, and the rows learn while it is open what the
//! programs and servers of this computer say.

use super::{chatgpt, key, one_of, Done, Place};
use crate::chat::commands::eva::wait_or_leave;
use eva_doctor::LaneKeySource;
use eva_plugins::sign_ins::{SignIn, Way, ALL, GCLOUD, OPENROUTER};
use eva_tui::{Choice, Keys, Paint, Row, Screen, Table, Took};
use std::io::{self, Write};
use std::sync::mpsc::{channel, Receiver, TryRecvError};

/// What is known about a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum State {
    Asking,
    /// It can be used now.
    Ready(String),
    /// Its program is here, and does not say whether somebody is signed in.
    Found(String),
    /// It needs the person, and why.
    Open(String),
}

/// What the person took.
pub(super) enum Taken {
    One(&'static SignIn),
    /// A key that was pasted into the list.
    Key(String),
}

/// Ask each way whether it is there, all at the same time. The end of the channel says that all
/// of them answered.
pub(super) fn look(place: &Place) -> Receiver<(usize, State)> {
    let (send, heard) = channel();
    for (at, one) in ALL.iter().enumerate() {
        let (send, place, way) = (send.clone(), place.clone(), one.way);
        std::thread::spawn(move || {
            let here = &place.here;
            let state = match way {
                Way::ChatGpt => chatgpt::state(&place),
                Way::Program(program) if here.find(program.command).is_none() => State::Open("not installed".into()),
                // Nothing is started only to find it out: such a program takes seconds.
                Way::Program(program) if program.status.is_empty() => State::Found("installed".into()),
                Way::Program(program) => match here.signed_in(program) {
                    Some(true) => State::Ready("signed in".into()),
                    _ => State::Open("sign in".into()),
                },
                Way::OpenRouter => with_key(&key::here(&place, OPENROUTER.address), "sign in"),
                Way::Key(service) => with_key(&key::here(&place, service.address), "paste a key"),
                Way::AnyKey => State::Open("paste a key".into()),
                Way::Address => match super::address::there(&place).len() {
                    0 => State::Open("type an address".into()),
                    1 => State::Ready("1 service".into()),
                    count => State::Ready(format!("{count} services")),
                },
                Way::GoogleCloud if crate::front::models::lanes(&place.data).iter().any(|lane| lane.kind == "vertex" && lane.key_spec.is_some()) => State::Ready("key or service account".into()),
                Way::GoogleCloud if here.google_signed_in() && here.find(GCLOUD.command).is_some() => State::Ready("signed in".into()),
                Way::GoogleCloud if here.find(GCLOUD.command).is_none() => State::Open("API key or install gcloud".into()),
                Way::GoogleCloud => State::Open("sign in".into()),
                Way::VertexKey if crate::front::models::lanes(&place.data).iter().any(|lane| lane.kind == "vertex" && crate::lane_uses_api_key(lane)) => State::Ready("key found".into()),
                Way::VertexKey => State::Open("paste a key or file path".into()),
                Way::No(_) => State::Open("not possible".into()),
                Way::Here => match here.servers().as_slice() {
                    [] => State::Open("none answers".into()),
                    [(name, count)] => State::Ready(format!("{name} · {count} model{}", if *count == 1 { "" } else { "s" })),
                    many => State::Ready(format!("{} servers · {} models", many.len(), many.iter().map(|(_, count)| count).sum::<usize>())),
                },
            };
            // Nobody listens any more when the list was closed.
            let _ = send.send((at, state));
        });
    }
    heard
}

fn with_key(models: &[crate::ConfiguredLane], open: &str) -> State {
    let named = models.iter().filter_map(|lane| lane.key_spec.as_ref()).find(|spec| matches!(&spec.source, LaneKeySource::EnvVar(_)));
    match (models.len(), named) {
        (0, _) => State::Open(open.into()),
        (_, Some(spec)) => State::Ready(match &spec.source {
            LaneKeySource::EnvVar(name) => format!("key in {name}"),
            _ => "key found".into(),
        }),
        (1, _) => State::Ready("key found · 1 model".into()),
        (count, _) => State::Ready(format!("key found · {count} models")),
    }
}

/// The rows with the ones that are ready first, and which sign-in each one is.
pub(super) fn sorted(states: &[State]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..ALL.len()).collect();
    order.sort_by_key(|at| match states[*at] {
        State::Ready(_) => 0,
        State::Found(_) => 1,
        _ => 2,
    });
    order
}

fn row(one: &SignIn, state: &State) -> Row {
    let there = matches!(state, State::Ready(_) | State::Found(_));
    let state = match state {
        State::Asking => "asking …",
        State::Ready(words) | State::Found(words) | State::Open(words) => words,
    };
    Row { also: format!("{} {}", one.id, one.words.join(" ")), rare: one.rare && !there, ..Row::new(&[one.name, one.about, state]) }
}

/// Take one of the ways that are signed in or have a key.
pub(super) fn signed_in<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place) -> io::Result<Result<&'static SignIn, Done>> {
    let heard = look(place);
    let there = wait_or_leave(screen, "Looking for what is signed in", move || {
        let mut there: Vec<(usize, String)> = heard.into_iter().filter_map(|(at, state)| match state {
            State::Ready(words) | State::Found(words) if ALL[at].way != Way::Here => Some((at, words)),
            _ => None,
        }).collect();
        there.sort();
        there
    })?;
    let Some(there) = there else { return Ok(Err(Done::Back)) };
    if there.is_empty() {
        screen.say("Nobody is signed in here, and there is no key.", Paint::dim)?;
        // Not back: the overview draws itself again then, and nobody could read this.
        return Ok(Err(Done::Stay));
    }
    let rows: Vec<(&str, &str)> = there.iter().map(|(at, words)| (ALL[*at].name, words.as_str())).collect();
    Ok(one_of(screen, "Sign out of", &rows)?.map(|row| &ALL[there[row].0]).ok_or(Done::Back))
}

pub(super) fn choose<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, find: &str) -> io::Result<Option<Taken>> {
    let mut states = vec![State::Asking; ALL.len()];
    let mut order = sorted(&states);
    let mut heard = Some(look(place));
    let rows = |order: &[usize], states: &[State]| order.iter().map(|at| row(&ALL[*at], &states[*at])).collect::<Vec<_>>();
    let rare = ALL.iter().filter(|one| one.rare).count();
    let mut table = Table {
        title: "Sign in".into(),
        rows: rows(&order, &states),
        gives_way: vec![1],
        keys: if rare > 0 { format!("Enter takes it · type to find {rare} more · Esc closes") } else { "Enter takes it · Esc closes".into() },
        find: find.into(),
        filling: true,
        secret: Some(super::is_secret_input),
        ..Table::default()
    };
    let choice = screen.table(&mut table, |table| {
        let Some(channel) = &heard else { return };
        loop {
            match channel.try_recv() {
                Ok((at, state)) => {
                    states[at] = state;
                    order = sorted(&states);
                    table.refill(rows(&order, &states));
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        (heard, table.filling) = (None, false);
    })?;
    Ok(match choice {
        Choice::Made(Took::Row(at, _)) => Some(Taken::One(&ALL[order[at]])),
        Choice::Made(Took::Typed) => Some(Taken::Key(table.find.trim().to_string())),
        _ => None,
    })
}
