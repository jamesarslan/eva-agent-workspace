use super::*;

type PlaceHook = Box<dyn FnMut(&Path, &Path) -> io::Result<FileIdentity>>;
type RemoveHook = Box<dyn FnMut(&Path) -> io::Result<()>>;
type RestoreHook = Box<dyn FnMut(&Path, &Path) -> io::Result<()>>;

struct HookedOps {
    on_place: Option<PlaceHook>,
    on_remove: Option<RemoveHook>,
    on_restore: Option<RestoreHook>,
}

impl HookedOps {
    fn new() -> Self {
        Self {
            on_place: None,
            on_remove: None,
            on_restore: None,
        }
    }
}

impl PublishOps for HookedOps {
    fn place_new(&mut self, src: &Path, dest: &Path) -> io::Result<FileIdentity> {
        if let Some(hook) = self.on_place.as_mut() {
            hook(src, dest)
        } else {
            place_no_clobber(src, dest)
        }
    }

    fn remove_published(&mut self, dest: &Path) -> io::Result<()> {
        if let Some(hook) = self.on_remove.as_mut() {
            hook(dest)
        } else {
            fs::remove_file(dest)
        }
    }

    fn restore_backup(&mut self, backup: &Path, dest: &Path) -> io::Result<()> {
        if let Some(hook) = self.on_restore.as_mut() {
            hook(backup, dest)
        } else {
            restore_no_clobber(backup, dest)
        }
    }
}

fn setup_stage(cwd: &Path, glb: &[u8], obj: &[u8], png: &[u8]) -> (TempDir, PathBuf) {
    let stage = tempfile::Builder::new()
        .prefix(".eva-sculta-")
        .tempdir_in(cwd)
        .unwrap();
    let stage_path = stage.path().to_path_buf();
    fs::write(stage_path.join("scene.glb"), glb).unwrap();
    fs::write(stage_path.join("scene.obj"), obj).unwrap();
    fs::write(stage_path.join("scene.png"), png).unwrap();
    (stage, stage_path)
}

fn tower_name() -> ValidatedName {
    ValidatedName::parse("tower.sculta").unwrap()
}

#[test]
fn replace_partial_failure_restores_previous_outputs_and_cleans_up_stage() {
    let cwd = tempfile::tempdir().unwrap();
    fs::write(cwd.path().join("tower.glb"), b"OLD_GLB").unwrap();
    fs::write(cwd.path().join("tower.obj"), b"OLD_OBJ").unwrap();
    fs::write(cwd.path().join("tower.png"), b"OLD_PNG").unwrap();
    let (stage, stage_path) = setup_stage(cwd.path(), b"NEW_GLB", b"NEW_OBJ", b"NEW_PNG");

    let mut ops = HookedOps::new();
    ops.on_place = Some(Box::new(|src, dest| {
        if dest.file_name().and_then(|n| n.to_str()) == Some("tower.obj") {
            return Err(io::Error::other("simulated write failure"));
        }
        place_no_clobber(src, dest)
    }));

    let err = publish_outputs_with(cwd.path(), stage, &tower_name(), true, &mut ops).unwrap_err();
    assert!(err.contains("Could not replace 'tower.obj'"), "err: {err}");
    assert!(err.contains("simulated write failure"), "err: {err}");
    assert!(!err.contains("retained"), "err: {err}");
    assert_eq!(fs::read(cwd.path().join("tower.glb")).unwrap(), b"OLD_GLB");
    assert_eq!(fs::read(cwd.path().join("tower.obj")).unwrap(), b"OLD_OBJ");
    assert_eq!(fs::read(cwd.path().join("tower.png")).unwrap(), b"OLD_PNG");
    assert!(
        !stage_path.exists(),
        "stage should be removed when rollback fully succeeds"
    );
}

#[test]
fn replace_rollback_restore_failure_retains_backups_and_reports_recovery() {
    let cwd = tempfile::tempdir().unwrap();
    fs::write(cwd.path().join("tower.glb"), b"OLD_GLB").unwrap();
    fs::write(cwd.path().join("tower.obj"), b"OLD_OBJ").unwrap();
    fs::write(cwd.path().join("tower.png"), b"OLD_PNG").unwrap();
    let (stage, stage_path) = setup_stage(cwd.path(), b"NEW_GLB", b"NEW_OBJ", b"NEW_PNG");

    let mut ops = HookedOps::new();
    ops.on_place = Some(Box::new(|src, dest| {
        if dest.file_name().and_then(|n| n.to_str()) == Some("tower.obj") {
            return Err(io::Error::other("simulated replace failure"));
        }
        place_no_clobber(src, dest)
    }));
    ops.on_restore = Some(Box::new(|backup, dest| {
        if dest.file_name().and_then(|n| n.to_str()) == Some("tower.glb") {
            return Err(io::Error::other("simulated restore failure"));
        }
        restore_no_clobber(backup, dest)
    }));

    let err = publish_outputs_with(cwd.path(), stage, &tower_name(), true, &mut ops).unwrap_err();
    let backup_dir = stage_path.join(".backup");
    assert!(backup_dir.is_dir(), "backup folder must be retained: {err}");
    assert_eq!(fs::read(backup_dir.join("tower.glb")).unwrap(), b"OLD_GLB");
    assert!(!backup_dir.join("tower.obj").exists());
    assert_eq!(fs::read(cwd.path().join("tower.obj")).unwrap(), b"OLD_OBJ");
    assert_eq!(fs::read(cwd.path().join("tower.png")).unwrap(), b"OLD_PNG");
    assert!(!cwd.path().join("tower.glb").exists());
    assert!(err.contains("tower.glb"), "err: {err}");
    assert!(err.contains("simulated restore failure"), "err: {err}");
    assert!(
        err.contains(&backup_dir.display().to_string()),
        "err: {err}"
    );
    assert!(err.contains("recover"), "err: {err}");
}

#[test]
fn replace_pending_restore_failure_retains_backup_when_unrelated_path_appears() {
    let cwd = tempfile::tempdir().unwrap();
    fs::write(cwd.path().join("tower.glb"), b"OLD_GLB").unwrap();
    fs::write(cwd.path().join("tower.obj"), b"OLD_OBJ").unwrap();
    fs::write(cwd.path().join("tower.png"), b"OLD_PNG").unwrap();
    let (stage, stage_path) = setup_stage(cwd.path(), b"NEW_GLB", b"NEW_OBJ", b"NEW_PNG");

    let mut ops = HookedOps::new();
    ops.on_place = Some(Box::new(|src, dest| {
        if dest.file_name().and_then(|n| n.to_str()) == Some("tower.obj") {
            fs::write(dest, b"UNRELATED_APPEARED").unwrap();
        }
        place_no_clobber(src, dest)
    }));

    let err = publish_outputs_with(cwd.path(), stage, &tower_name(), true, &mut ops).unwrap_err();
    let backup_dir = stage_path.join(".backup");
    assert_eq!(
        fs::read(cwd.path().join("tower.obj")).unwrap(),
        b"UNRELATED_APPEARED"
    );
    assert_eq!(fs::read(cwd.path().join("tower.glb")).unwrap(), b"OLD_GLB");
    assert_eq!(fs::read(cwd.path().join("tower.png")).unwrap(), b"OLD_PNG");
    assert!(backup_dir.is_dir(), "backup folder must be retained: {err}");
    assert_eq!(fs::read(backup_dir.join("tower.obj")).unwrap(), b"OLD_OBJ");
    assert!(!backup_dir.join("tower.glb").exists());
    assert!(err.contains("tower.obj"), "err: {err}");
    assert!(
        err.contains(&backup_dir.display().to_string()),
        "err: {err}"
    );
    assert!(err.contains("recover"), "err: {err}");
}

#[test]
fn replace_rollback_refuses_to_remove_unrelated_path_and_retains_backup() {
    let cwd = tempfile::tempdir().unwrap();
    fs::write(cwd.path().join("tower.glb"), b"OLD_GLB").unwrap();
    fs::write(cwd.path().join("tower.obj"), b"OLD_OBJ").unwrap();
    fs::write(cwd.path().join("tower.png"), b"OLD_PNG").unwrap();
    let (stage, stage_path) = setup_stage(cwd.path(), b"NEW_GLB_01", b"NEW_OBJ", b"NEW_PNG");

    let glb_dest = cwd.path().join("tower.glb");
    let mut ops = HookedOps::new();
    ops.on_place = Some(Box::new(move |src, dest| {
        if dest.file_name().and_then(|n| n.to_str()) == Some("tower.obj") {
            fs::remove_file(&glb_dest).unwrap();
            fs::write(&glb_dest, b"OTHER_DATA").unwrap();
            return Err(io::Error::other("simulated obj failure"));
        }
        place_no_clobber(src, dest)
    }));

    let err = publish_outputs_with(cwd.path(), stage, &tower_name(), true, &mut ops).unwrap_err();
    let backup_dir = stage_path.join(".backup");
    assert_eq!(
        fs::read(cwd.path().join("tower.glb")).unwrap(),
        b"OTHER_DATA"
    );
    assert_eq!(fs::read(cwd.path().join("tower.obj")).unwrap(), b"OLD_OBJ");
    assert_eq!(fs::read(cwd.path().join("tower.png")).unwrap(), b"OLD_PNG");
    assert!(backup_dir.is_dir(), "backup folder must be retained: {err}");
    assert_eq!(fs::read(backup_dir.join("tower.glb")).unwrap(), b"OLD_GLB");
    assert!(err.contains("tower.glb"), "err: {err}");
    assert!(
        err.contains(&backup_dir.display().to_string()),
        "err: {err}"
    );
}

#[test]
fn replace_rollback_remove_failure_retains_backup_without_clobbering() {
    let cwd = tempfile::tempdir().unwrap();
    fs::write(cwd.path().join("tower.glb"), b"OLD_GLB").unwrap();
    fs::write(cwd.path().join("tower.obj"), b"OLD_OBJ").unwrap();
    fs::write(cwd.path().join("tower.png"), b"OLD_PNG").unwrap();
    let (stage, stage_path) = setup_stage(cwd.path(), b"NEW_GLB", b"NEW_OBJ", b"NEW_PNG");

    let mut ops = HookedOps::new();
    ops.on_place = Some(Box::new(|src, dest| {
        if dest.file_name().and_then(|n| n.to_str()) == Some("tower.obj") {
            return Err(io::Error::other("simulated obj failure"));
        }
        place_no_clobber(src, dest)
    }));
    ops.on_remove = Some(Box::new(|dest| {
        if dest.file_name().and_then(|n| n.to_str()) == Some("tower.glb") {
            return Err(io::Error::other("simulated unlink failure"));
        }
        fs::remove_file(dest)
    }));

    let err = publish_outputs_with(cwd.path(), stage, &tower_name(), true, &mut ops).unwrap_err();
    let backup_dir = stage_path.join(".backup");
    assert_eq!(fs::read(cwd.path().join("tower.glb")).unwrap(), b"NEW_GLB");
    assert_eq!(fs::read(cwd.path().join("tower.obj")).unwrap(), b"OLD_OBJ");
    assert_eq!(fs::read(cwd.path().join("tower.png")).unwrap(), b"OLD_PNG");
    assert!(backup_dir.is_dir(), "backup folder must be retained: {err}");
    assert_eq!(fs::read(backup_dir.join("tower.glb")).unwrap(), b"OLD_GLB");
    assert!(err.contains("tower.glb"), "err: {err}");
    assert!(err.contains("simulated unlink failure"), "err: {err}");
    assert!(
        err.contains(&backup_dir.display().to_string()),
        "err: {err}"
    );
}

#[test]
fn first_install_never_overwrites_unrelated_path_and_rolls_back_created_files() {
    let cwd = tempfile::tempdir().unwrap();
    let (stage, stage_path) = setup_stage(cwd.path(), b"NEW_GLB", b"NEW_OBJ", b"NEW_PNG");

    let mut ops = HookedOps::new();
    ops.on_place = Some(Box::new(|src, dest| {
        if dest.file_name().and_then(|n| n.to_str()) == Some("tower.obj") {
            fs::write(dest, b"KEEP_UNRELATED").unwrap();
        }
        place_no_clobber(src, dest)
    }));

    let err = publish_outputs_with(cwd.path(), stage, &tower_name(), false, &mut ops).unwrap_err();
    assert!(err.contains("Could not write 'tower.obj'"), "err: {err}");
    assert_eq!(
        fs::read(cwd.path().join("tower.obj")).unwrap(),
        b"KEEP_UNRELATED"
    );
    assert!(!cwd.path().join("tower.glb").exists());
    assert!(!cwd.path().join("tower.png").exists());
    assert!(!stage_path.exists());
}

#[test]
fn first_install_rollback_avoids_removing_unrelated_path() {
    let cwd = tempfile::tempdir().unwrap();
    let (stage, stage_path) = setup_stage(cwd.path(), b"NEW_GLB_01", b"NEW_OBJ", b"NEW_PNG");

    let glb_dest = cwd.path().join("tower.glb");
    let mut ops = HookedOps::new();
    ops.on_place = Some(Box::new(move |src, dest| {
        if dest.file_name().and_then(|n| n.to_str()) == Some("tower.obj") {
            // The replacement can have the same size and timestamp as our file.
            let stamp = fs::metadata(&glb_dest).unwrap().modified().unwrap();
            fs::remove_file(&glb_dest).unwrap();
            fs::write(&glb_dest, b"OTHER_DATA").unwrap();
            let other = OpenOptions::new().write(true).open(&glb_dest).unwrap();
            other.set_modified(stamp).unwrap();
            return Err(io::Error::other("simulated obj failure"));
        }
        place_no_clobber(src, dest)
    }));

    let err = publish_outputs_with(cwd.path(), stage, &tower_name(), false, &mut ops).unwrap_err();
    assert_eq!(
        fs::read(cwd.path().join("tower.glb")).unwrap(),
        b"OTHER_DATA"
    );
    assert!(!cwd.path().join("tower.obj").exists());
    assert!(!cwd.path().join("tower.png").exists());
    assert!(!stage_path.exists());
    assert!(err.contains("tower.glb"), "err: {err}");
    assert!(err.contains("untouched"), "err: {err}");
}

#[cfg(unix)]
#[test]
fn unix_rollback_avoids_removing_symlink_that_replaced_published_file() {
    use std::os::unix::fs::symlink;

    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("outside.txt");
    fs::write(&secret, b"OUTSIDE_KEEP").unwrap();

    let cwd = tempfile::tempdir().unwrap();
    fs::write(cwd.path().join("tower.glb"), b"OLD_GLB").unwrap();
    fs::write(cwd.path().join("tower.obj"), b"OLD_OBJ").unwrap();
    fs::write(cwd.path().join("tower.png"), b"OLD_PNG").unwrap();
    let (stage, stage_path) = setup_stage(cwd.path(), b"NEW_GLB", b"NEW_OBJ", b"NEW_PNG");

    let glb_dest = cwd.path().join("tower.glb");
    let secret_for_hook = secret.clone();
    let mut ops = HookedOps::new();
    ops.on_place = Some(Box::new(move |src, dest| {
        if dest.file_name().and_then(|n| n.to_str()) == Some("tower.obj") {
            fs::remove_file(&glb_dest).unwrap();
            symlink(&secret_for_hook, &glb_dest).unwrap();
            return Err(io::Error::other("simulated obj failure"));
        }
        place_no_clobber(src, dest)
    }));

    let err = publish_outputs_with(cwd.path(), stage, &tower_name(), true, &mut ops).unwrap_err();
    let backup_dir = stage_path.join(".backup");
    assert!(fs::symlink_metadata(cwd.path().join("tower.glb"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read(&secret).unwrap(), b"OUTSIDE_KEEP");
    assert_eq!(fs::read(cwd.path().join("tower.obj")).unwrap(), b"OLD_OBJ");
    assert_eq!(fs::read(backup_dir.join("tower.glb")).unwrap(), b"OLD_GLB");
    assert!(err.contains("tower.glb"), "err: {err}");
    assert!(err.contains("symbolic links"), "err: {err}");
    assert!(
        err.contains(&backup_dir.display().to_string()),
        "err: {err}"
    );
}
