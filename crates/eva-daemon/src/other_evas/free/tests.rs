use super::*;
use crate::other_evas::machines;
use eva_machines::other_eva::Told;
use eva_worklevel::{SetFrom, WorkLevel};
use serde_json::json;

const GPU_BOX: &str = "demo@192.0.2.10";
const LAPTOP: &str = "demo@192.0.2.11";

/// Both yeses for one saved computer.
pub(crate) fn allow(db: &EvaDb, target: &str, boxes: Boxes) {
    allow_here(db, target, boxes);
    told(db, target, true);
}

/// Only the yes that is given here.
pub(crate) fn allow_here(db: &EvaDb, target: &str, boxes: Boxes) {
    db.stop_asking(&scope_for_yes(db, target).unwrap(), "local-owner", boxes).unwrap();
}

/// The yes for the work of other Evas on the computer with this database.
pub(crate) fn allow_others(db: &EvaDb, boxes: Boxes) {
    db.stop_asking(&Scope::OtherEvas, "local-owner", boxes).unwrap();
}

/// What the Eva on that computer said about its own switch.
fn told(db: &EvaDb, target: &str, free_work: bool) {
    let saved = machines(&db.data_dir());
    let before = saved.eva_told(target).unwrap_or_default();
    saved.set_eva_told(target, Told { free_work, ..before }).unwrap();
}

fn at(db: &EvaDb, level: WorkLevel) {
    eva_worklevel::set(&db.data_dir(), level, SetFrom::Computer).unwrap();
}

fn home() -> (tempfile::TempDir, EvaDb) {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    at(&db, WorkLevel::Balanced);
    for (name, target) in [("gpu-box", GPU_BOX), ("laptop", LAPTOP)] {
        machines(&db.data_dir()).save(name, target).unwrap();
    }
    (dir, db)
}

fn rows(db: &EvaDb) -> i64 {
    db.open_conn().unwrap().query_row("SELECT COUNT(*) FROM asking_off", [], |r| r.get(0)).unwrap()
}

#[test]
fn only_work_on_the_computer_that_was_allowed_is_free() {
    let (_dir, db) = home();
    let free = |tool: &str, computer: Value| for_step(&db, tool, &json!({"do": "run", "computer": computer})).is_some();
    assert!(here(&db).is_none());
    assert!(!free("work_on_computer", "gpu-box".into()), "nobody allowed anything");
    allow(&db, GPU_BOX, Boxes::default());
    assert!(here(&db).is_none(), "the yes for work there is none for work here");
    assert!(free("work_on_computer", "gpu-box".into()));
    assert!(free("work_on_computer", GPU_BOX.into()));
    for other in ["laptop", "here", "", "all", "demo@192.0.2.12"] {
        assert!(!free("work_on_computer", other.into()), "{other}");
    }
    assert!(!free("work_on_computer", Value::Null));
    assert!(!free("run_command", "gpu-box".into()), "a step on this computer keeps the mode of the chat");
}

#[test]
fn free_work_takes_a_yes_on_each_side() {
    let (_dir, db) = home();
    let free = || for_computer(&db, GPU_BOX);
    allow_here(&db, GPU_BOX, Boxes { in_my_name: true, deletes: false });
    assert!(free().is_none(), "nobody asked the other Eva yet");
    told(&db, GPU_BOX, false);
    assert!(free().is_none(), "allowed here and not there");
    told(&db, LAPTOP, true);
    assert!(for_computer(&db, LAPTOP).is_none(), "allowed there and not here");
    told(&db, GPU_BOX, true);
    assert_eq!(free(), Some(Boxes { in_my_name: true, deletes: false }));

    at(&db, WorkLevel::Safe);
    assert!(free().is_none(), "at Safe Eva asks before everything");
    at(&db, WorkLevel::Balanced);
    assert!(free().is_some());
    told(&db, GPU_BOX, false);
    assert!(free().is_none(), "its owner turned it off there");
    told(&db, GPU_BOX, true);
    assert!(db.ask_again(&scope(&db, GPU_BOX)));
    assert!(free().is_none(), "the owner turned it off here");
}

#[test]
fn a_computer_that_is_removed_or_has_another_address_loses_the_yes() {
    let (_dir, db) = home();
    let computers = machines(&db.data_dir());
    let free = |target| for_computer(&db, target).is_some();
    allow(&db, GPU_BOX, Boxes::default());
    computers.rename(GPU_BOX, "big-box").unwrap();
    assert!(free(GPU_BOX), "another name is the same computer");

    // The name now stands for another address.
    computers.save("big-box", LAPTOP).unwrap();
    told(&db, LAPTOP, true);
    assert!(!free(LAPTOP));

    computers.set_port(GPU_BOX, Some(2222)).unwrap();
    told(&db, GPU_BOX, true);
    assert!(!free(GPU_BOX), "another port is another address");
    computers.set_port(GPU_BOX, None).unwrap();
    assert!(!free(GPU_BOX), "and the way back brings no old yes");

    // Removed and added again by the terminal while Eva did not run.
    allow(&db, GPU_BOX, Boxes::default());
    assert!(free(GPU_BOX));
    computers.remove(GPU_BOX).unwrap();
    assert!(!free(GPU_BOX), "a computer that is not saved is never free");
    computers.save("gpu-box", GPU_BOX).unwrap();
    told(&db, GPU_BOX, true);
    assert!(!free(GPU_BOX));
    allow(&db, GPU_BOX, Boxes::default());
    assert!(free(GPU_BOX));
    assert_eq!(rows(&db), 1, "old rows go away with the next yes");

    allow(&db, "demo@192.0.2.1", Boxes::default());
    forget(&db, "demo@192.0.2.1");
    assert!(rows(&db) == 1 && free(GPU_BOX), "a similar address keeps its own");
    forget(&db, GPU_BOX);
    assert!(rows(&db) == 0 && !free(GPU_BOX));
}

#[test]
fn the_overview_says_whether_other_evas_work_freely_here() {
    let (_dir, db) = home();
    let boxes = Boxes { in_my_name: false, deletes: true };
    db.stop_asking(&Scope::OtherEvas, "local-owner", boxes).unwrap();
    assert_eq!(here(&db), Some(boxes));
    assert!(for_computer(&db, GPU_BOX).is_none(), "the yes for work here is none for work there");
    at(&db, WorkLevel::Safe);
    assert!(here(&db).is_none());
    at(&db, WorkLevel::Balanced);
    db.ask_again(&Scope::OtherEvas);
    assert!(here(&db).is_none());
}
