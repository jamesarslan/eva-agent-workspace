//! A ChatGPT sign-in as the model of `eva run` and `eva chat --local`. Either Codex, which has the
//! sign-in, asks the model, or Eva asks it with a sign-in of her own. The tools and the approvals
//! are Eva's in both.

use super::run::Failure;
use super::EXIT_AUTH_ERROR;
use crate::eva_data_dir;
use eva_harness::HarnessError;
use eva_plugins::profiles;
use eva_router::LaneKind;
use eva_turns::{codex, plan};

/// The name of the sign-in that Codex itself uses.
const USUAL: &str = "codex";
const PROGRAM: &str = "codex";

/// A sign-in that a person named.
pub(super) struct Account {
    /// What finds it again: [`USUAL`], or the ID from `eva accounts list`.
    pub(super) id: String,
    label: String,
    program: String,
    /// The folder of an account that Eva keeps apart. Empty for the usual sign-in.
    home: String,
    /// Eva's own sign-in, which needs no Codex.
    own: bool,
}

impl Account {
    pub(super) fn usual(program: &str) -> Self {
        let program = if program.is_empty() { PROGRAM } else { program };
        Self { id: USUAL.into(), label: "ChatGPT".into(), program: program.into(), home: String::new(), own: false }
    }

    /// The sign-in called `name`: `chatgpt`, or an account from `eva accounts list` by its name or ID.
    pub(super) fn named(name: &str) -> Result<Self, String> {
        let name = name.trim();
        if [USUAL, "chatgpt"].iter().any(|usual| name.eq_ignore_ascii_case(usual)) {
            return Ok(Self::usual(PROGRAM));
        }
        if let Some(own) = Self::own(name) {
            return own;
        }
        let apart = |id: &str, label: &str| -> Result<Self, String> {
            let home = profiles::profile_dir(&eva_data_dir(), id, false)
                .map_err(|_| format!("The files of the account \"{label}\" are not on this computer."))?;
            let home = home.to_string_lossy().into_owned();
            Ok(Self { id: id.into(), label: label.into(), program: PROGRAM.into(), home, own: false })
        };
        // One that is kept here needs no running Eva.
        let kept = crate::front::accounts::plans(&eva_data_dir()).into_iter().find(|(id, label)| id == name || label.eq_ignore_ascii_case(name));
        if let Some((id, label)) = kept {
            return apart(&id, &label);
        }
        #[cfg(feature = "full")]
        {
            match crate::work_cmd::profiles::codex_account(name)? {
                Some(found) if found.linked => Ok(Self { id: found.id, label: found.label, ..Self::usual(PROGRAM) }),
                Some(found) => apart(&found.id, &found.label),
                // The ID is the name of the folder, so that one works without the running Eva.
                None => apart(name, name).map_err(|_| {
                    format!("Start Eva to use the account \"{name}\", or use --account chatgpt for the one Codex is signed in to.")
                }),
            }
        }
        #[cfg(not(feature = "full"))]
        {
            apart(name, name).map_err(|_| {
                format!("Could not find the account \"{name}\". Use --account chatgpt for the one Codex is signed in to.")
            })
        }
    }

    /// Eva's own sign-in called `name`, by its name in Eva or its e-mail address. `None` when there
    /// is none.
    fn own(name: &str) -> Option<Result<Self, String>> {
        let accounts = plan::accounts(&eva_data_dir()).list().unwrap_or_default();
        let found = accounts.into_iter().find(|one| plan::name(&one.id) == name || one.label.eq_ignore_ascii_case(name));
        match found {
            Some(found) if !found.signed_in => {
                Some(Err(format!("{} is signed out. Sign in again with: eva chatgpt sign-in --account {}", found.label, plan::name(&found.id))))
            }
            Some(found) => Some(Ok(Self::of_eva(found.id, found.label))),
            None if plan::id(name).is_some() => Some(Err(format!("There is no ChatGPT account called \"{name}\". See them with: eva chatgpt"))),
            None => None,
        }
    }

    fn of_eva(id: String, label: String) -> Self {
        Self { id: plan::name(&id), label, program: String::new(), home: String::new(), own: true }
    }

    /// Eva's own sign-in that can answer, for when nobody named one and Codex has none.
    pub(super) fn first_own() -> Option<Self> {
        plan::ready(&eva_data_dir()).into_iter().next().map(|one| Self::of_eva(one.id, one.label))
    }

    /// The lane for `model`, or for the model that a person gets without choosing one. Codex has
    /// to be signed in for this.
    pub(super) fn lane(&self, model: &str) -> Result<LaneKind, Failure> {
        if let Some(account) = plan::id(&self.id).filter(|_| self.own) {
            let models = plan::models(&eva_data_dir(), account, false).map_err(|why| Failure::new(EXIT_AUTH_ERROR, why.to_string()))?;
            let names: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
            let model = match names.first() {
                Some(first) if model.is_empty() => first,
                Some(_) if names.contains(&model) => model,
                Some(_) => return Err(no_model(model, &names)),
                None => return Err("OpenAI lists no model for this ChatGPT plan now.".to_string().into()),
            };
            let folder = eva_data_dir().join(plan::sign_in::FOLDER).to_string_lossy().into_owned();
            return Ok(LaneKind::ChatGpt { folder, account: account.into(), model: model.into() });
        }
        let home = Some(&self.home).filter(|home| !home.is_empty()).map(Into::into);
        let sign_in = codex::SignIn { program: self.program.clone(), home };
        let models = codex::models(&sign_in).map_err(|e| match e {
            HarnessError::ModelAccount(why) => Failure::new(EXIT_AUTH_ERROR, why),
            other => other.to_string().into(),
        })?;
        let known = models.iter().find(|m| if model.is_empty() { m.is_default } else { m.id == model });
        let model = match known {
            Some(known) => known.id.clone(),
            None if model.is_empty() || models.is_empty() => model.into(),
            None => {
                let names: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
                return Err(no_model(model, &names));
            }
        };
        Ok(LaneKind::Codex { bin: self.program.clone(), home: self.home.clone(), model })
    }

    pub(super) fn place(&self) -> String {
        if self.own {
            format!("your ChatGPT plan, with Eva's own sign-in ({})", self.label)
        } else if self.id == USUAL {
            "your ChatGPT plan, through Codex".into()
        } else {
            format!("your ChatGPT plan, through Codex ({})", self.label)
        }
    }
}

fn no_model(model: &str, names: &[&str]) -> Failure {
    format!("This ChatGPT sign-in has no model \"{model}\". Choose one of: {}.", names.join(", ")).into()
}
