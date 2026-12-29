//! What a session takes besides text, in one place for the message box and for the message itself.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Takes {
    /// Any file: pictures, PDFs, videos, texts and the rest.
    pub files: bool,
    /// Whether the model sees a picture.
    pub pictures: bool,
    /// One sentence about what does not work here.
    pub note: String,
}

/// The web page puts pictures for OMP into the message itself, so nothing else can add them.
const ONLY_THERE: &str = "Pictures for OMP go along on the web page only. For other files, choose Eva Native.";
const BLIND: &str = "The model of this session cannot see pictures. Choose another model, or remove the picture.";

fn takes(harness: HarnessKind, native_tools: bool, omp_sees: bool, model_sees: impl FnOnce() -> bool) -> Takes {
    let (files, pictures, note) = match harness {
        HarnessKind::Eva if native_tools => {
            let sees = model_sees();
            (true, sees, if sees { String::new() } else { BLIND.into() })
        }
        HarnessKind::Eva => (false, false, "This session takes only text. To send files, start a session with project tools.".into()),
        HarnessKind::Omp if omp_sees => (false, true, "OMP takes only pictures here. For other files, choose Eva Native.".into()),
        HarnessKind::Omp => (false, false, omp_images::NO_IMAGES.into()),
        other => (false, false, format!("{} takes only text here. To send files, choose Eva Native.", other.label())),
    };
    Takes { files, pictures, note }
}

impl Takes {
    /// Why a session that keeps no files refuses one that is sent to it.
    pub(crate) fn refusal(self) -> String {
        if self.pictures { ONLY_THERE.into() } else { self.note }
    }
}

impl WorkSessionManager {
    /// May ask the person's own server whether its model sees, so call it where waiting is fine.
    pub(crate) fn takes(&self, id: &str) -> Result<Takes, WorkSessionError> {
        let session = self.get_session(id)?;
        let live = self.get_live(id);
        let preset = live.as_ref().map_or(session.preset, |live| live.choice().preset);
        let harness = HarnessKind::parse(&session.harness).unwrap_or(HarnessKind::Eva);
        Ok(takes(harness, session.native_tools, live.is_some_and(|live| live.takes_images()), || {
            // Only a clear no counts. A model that nobody knows is asked with the picture.
            session_lineup(&self.cfg, &self.db, id, &preset, true)
                .map_or(true, |(lanes, _)| lanes.iter().any(|lane| eva_turns::takes_pictures(lane) != Some(false)))
        }))
    }

    /// Refuse files, or a picture for a model that cannot see it, before anything is saved.
    pub(super) async fn check_takes(self: &Arc<Self>, id: &str, files: &[String]) -> Result<(), WorkSessionError> {
        if files.is_empty() {
            return Ok(());
        }
        let picture = files.iter().any(|file| self.db.work_file(id, file).is_some_and(|f| f.kind == "image"));
        let (work, session) = (Arc::clone(self), id.to_string());
        let takes = tokio::task::spawn_blocking(move || work.takes(&session))
            .await
            .map_err(|_| WorkSessionError::Internal("Could not check the files.".into()))??;
        if !takes.files || picture && !takes.pictures {
            return Err(WorkSessionError::bad_request("no_files", takes.note));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_session_says_what_it_takes() {
        let of = |harness, tools, sees| takes(harness, tools, sees, || sees);
        assert_eq!(of(HarnessKind::Eva, true, true), Takes { files: true, pictures: true, note: String::new() });
        let blind = of(HarnessKind::Eva, true, false);
        assert!(blind.files && !blind.pictures && blind.note.contains("cannot see pictures"));
        assert!(!of(HarnessKind::Eva, false, true).files);
        let omp = of(HarnessKind::Omp, false, true);
        assert!(!omp.files && omp.pictures && omp.note.contains("only pictures"));
        // `eva work attach` sends pictures like any other file, and OMP does not get them that way.
        assert!(omp.refusal().contains("on the web page only"));
        assert_eq!(of(HarnessKind::Omp, false, false).refusal(), omp_images::NO_IMAGES);
        for other in [HarnessKind::Codex, HarnessKind::Claude, HarnessKind::Freehand] {
            let takes = of(other, false, true);
            assert!(!takes.files && !takes.pictures && takes.note.starts_with(other.label()), "{}", takes.note);
        }
    }
}
