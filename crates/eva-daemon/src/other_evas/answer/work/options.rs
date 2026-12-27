//! What a session on this computer can start with.
use crate::freehand_chat::{resolve_cli_bin, resolve_freehand_bin_with_env};
use crate::local::menu::{named, work_default};
use crate::other_evas::here::Here;
use crate::projects;
use crate::route::BinEnv;
use crate::work_sessions::{native_chat_default_lanes, native_tool_lane, HarnessKind};
use eva_machines::other_eva::work::{Named, No, Options, Place, Preset};
use std::collections::HashSet;
use std::path::Path;

fn kinds() -> impl Iterator<Item = HarnessKind> {
    let own = [HarnessKind::Eva, HarnessKind::Omp, HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Freehand];
    own.into_iter().chain(eva_acp::Program::ALL.map(HarnessKind::Acp))
}
/// Models of Eva Native that are offered. The ones she uses without a choice come first.
const MODELS: usize = 24;

pub(super) async fn answer(here: &Here, below: Option<String>) -> Result<Options, No> {
    let here = here.clone();
    tokio::task::spawn_blocking(move || {
        let listed = projects::list_folders(below.as_deref(), &here.home, &HashSet::new()).map_err(|_| No::NoFolder)?;
        if hidden(&here, Path::new(&listed.path))? {
            return Err(No::NoFolder);
        }
        let mut folders = Vec::new();
        for folder in listed.folders {
            if !hidden(&here, Path::new(&folder.path))? {
                folders.push(folder.name);
            }
        }
        let programs = programs(&here);
        Ok(Options {
            projects: projects(&here)?,
            presets: presets(&here, &programs),
            programs: programs.iter().map(|p| Named { id: p.as_str().into(), name: p.label().into() }).collect(),
            folders,
            no_sandbox: !here.sessions.sandbox_status().available,
        })
    })
    .await
    .unwrap_or(Err(No::Failed))
}

/// Whether the owner hides the project that this folder belongs to. For others it is not there then.
pub(super) fn hidden(here: &Here, folder: &Path) -> Result<bool, No> {
    let around = projects::projects_around(&here.db, folder).map_err(|_| No::Failed)?;
    Ok(around.iter().any(|project| !project.shown))
}

fn projects(here: &Here) -> Result<Vec<Place>, No> {
    let all = projects::list_projects(&here.db).map_err(|_| No::Failed)?;
    let clean = |text: &str| here.db.secrets_vault.scrub_output(text);
    let there = all.into_iter().filter(|p| p.shown && p.folder_exists);
    // Between two computers a folder is written with `/`, on Windows too, so that a name finds it.
    let folder = |path: &str| {
        let short = here.home.short(Path::new(path));
        if cfg!(windows) { short.replace('\\', "/") } else { short }
    };
    let place = |p: projects::Project| Place {
        name: clean(&p.name),
        folder: clean(&folder(&p.folder)),
        sandbox: p.sandbox_enabled,
        id: p.id,
    };
    Ok(there.map(place).collect())
}

pub(super) fn installed(here: &Here, kind: HarnessKind) -> bool {
    let env = BinEnv::from_process();
    match kind {
        HarnessKind::Eva => native_chat_default_lanes(&here.cfg, &here.db).is_ok_and(|lanes| lanes.iter().any(native_tool_lane)),
        HarnessKind::Freehand if here.sessions.harness_bin(&env, kind.as_str()).is_none() => {
            resolve_freehand_bin_with_env(&here.cfg.freehand, &env).is_some()
        }
        _ => here.sessions.harness_bin(&env, kind.binary()).is_some(),
    }
}

/// The one that the owner chose for Work comes first.
fn programs(here: &Here) -> Vec<HarnessKind> {
    let usual = work_default(&here.db).and_then(|pick| HarnessKind::parse(&pick.route.work.harness).ok());
    let mut found: Vec<_> = kinds().filter(|kind| installed(here, *kind)).collect();
    found.sort_by_key(|kind| Some(*kind) != usual);
    found
}

fn models(here: &Here) -> Vec<(String, named::Named)> {
    let lanes = native_chat_default_lanes(&here.cfg, &here.db).unwrap_or_default();
    let usual: Vec<String> = lanes.iter().filter(|lane| native_tool_lane(lane)).map(|lane| format!("lane:{}", lane.id)).collect();
    named::offered(&here.cfg, &here.db, &usual)
}

/// The model with a name from that list, or the one that these words fit best.
pub(super) fn model(here: &Here, name: &str) -> Option<named::Named> {
    let offered = models(here).into_iter().find(|(offered, _)| offered == name).map(|(_, row)| row);
    offered.or_else(|| named::by_words(&here.cfg, &here.db, name))
}

fn presets(here: &Here, programs: &[HarnessKind]) -> Vec<Preset> {
    let mut names: Vec<(HarnessKind, String)> = Vec::new();
    if programs.contains(&HarnessKind::Eva) {
        names.extend(models(here).into_iter().take(MODELS).map(|(name, _)| (HarnessKind::Eva, name)));
    }
    if programs.contains(&HarnessKind::Omp) {
        let config = eva_local::presets::default_omp_config_path();
        let known = resolve_cli_bin(&BinEnv::from_process(), "omp")
            .and_then(|bin| eva_local::presets::known_omp_capabilities(&bin, config.as_deref()));
        names.extend(known.into_iter().flat_map(|omp| omp.presets).map(|preset| (HarnessKind::Omp, preset.name)));
    }
    names.dedup();
    names.into_iter().map(|(program, name)| Preset { program: program.as_str().into(), name }).collect()
}
