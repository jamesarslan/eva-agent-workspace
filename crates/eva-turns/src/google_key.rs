//! Same-model API-key stand-in when Google's `gcloud` sign-in is missing or ran out.

use std::path::Path;

use eva_harness::HarnessError;
use eva_model_vertex::error::{is_gcloud_missing_error, is_reauth_error};
use eva_model_vertex::{TokenError, VertexError};
use eva_router::{ApiKey, Lane, LaneKind, ModelPurpose};

use crate::lane_model::LaneModelError;

/// Notice kind attached once per session when the API key stands in for Google's sign-in.
pub const NOTICE_KIND: &str = "google_api_key";

/// One-line notice shown once per session when the Google sign-in ran out and an API key answers.
pub const REAUTH_STAND_IN: &str = "The Google sign-in ran out, so your API key answers.";

/// One-line notice shown once per session when `gcloud` is missing and an API key answers.
pub const GCLOUD_MISSING_STAND_IN: &str =
    "Google Cloud CLI is not available here, so your API key answers.";

/// Whether `err` means Google's `gcloud` sign-in is missing or ran out (never 429, 5xx, or timeout).
pub fn is_dead_google_signin(err: &HarnessError) -> bool {
    notice(err).is_some()
}

/// Whether lane setup failed because Google's `gcloud` sign-in is missing or ran out.
pub fn is_dead_setup(err: &LaneModelError) -> bool {
    setup_notice(err).is_some()
}

/// Plain one-line notice for a runtime dead Google sign-in error.
pub fn notice(err: &HarnessError) -> Option<&'static str> {
    if is_reauth_error(err) {
        Some(REAUTH_STAND_IN)
    } else if is_gcloud_missing_error(err) {
        Some(GCLOUD_MISSING_STAND_IN)
    } else {
        None
    }
}

/// Plain one-line notice for a setup dead Google sign-in error.
pub fn setup_notice(err: &LaneModelError) -> Option<&'static str> {
    match err {
        LaneModelError::Vertex(verr) if verr.is_reauth_required() => Some(REAUTH_STAND_IN),
        LaneModelError::Vertex(
            VertexError::GcloudMissing | VertexError::Token(TokenError::CommandNotFound(_)),
        ) => Some(GCLOUD_MISSING_STAND_IN),
        _ => None,
    }
}

/// The Vertex model ID that `lane` uses for `purpose`, if `lane` is a Vertex lane.
pub fn vertex_model_for(lane: &Lane, purpose: ModelPurpose) -> Option<&str> {
    let LaneKind::Vertex { model, fast_model, .. } = &lane.kind else {
        return None;
    };
    let selected = match purpose {
        ModelPurpose::FastTool | ModelPurpose::Compaction => {
            let fast = fast_model.trim();
            if fast.is_empty() { model.trim() } else { fast }
        }
        ModelPurpose::Reasoning => model.trim(),
    };
    (!selected.is_empty()).then_some(selected)
}

/// The Google Cloud project of a personal `gcloud` Vertex lane, if `lane` uses personal sign-in.
///
/// Isolated here so adding another Google auth mode (such as a service-account file) only needs
/// to reject that mode in one place.
fn personal_google_project(lane: &Lane) -> Option<&str> {
    let LaneKind::Vertex {
        project_id,
        api_key: None,
        credentials_file: None,
        ..
    } = &lane.kind
    else {
        return None;
    };
    Some(project_id.trim())
}

/// Whether `key` is usable for a stand-in availability check without reading file contents.
fn usable_api_key(key: &ApiKey, home: Option<&Path>) -> bool {
    if key.is_empty() {
        return false;
    }
    if let Some(path) = key.file_path() {
        let expanded = eva_router::expand_path_if_tilde(path, home);
        return std::fs::metadata(&expanded).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
    }
    key.expose().bytes().all(|b| b.is_ascii_graphic())
}

fn find_stand_in<'a, 'b>(
    failed: &'b Lane,
    purpose: ModelPurpose,
    candidates: impl IntoIterator<Item = &'a Lane>,
    excluded: &[&str],
) -> Option<(&'a Lane, &'b str)> {
    let home = eva_router::default_home();
    find_stand_in_with_home(failed, purpose, candidates, excluded, home.as_deref())
}

fn find_stand_in_with_home<'a, 'b>(
    failed: &'b Lane,
    purpose: ModelPurpose,
    candidates: impl IntoIterator<Item = &'a Lane>,
    excluded: &[&str],
    home: Option<&Path>,
) -> Option<(&'a Lane, &'b str)> {
    let failed_project = personal_google_project(failed)?;
    let wanted = vertex_model_for(failed, purpose)?;
    let chosen = candidates.into_iter().find(|cand| {
        if !cand.enabled || !cand.matches_purpose(purpose) || cand.id == failed.id {
            return false;
        }
        if excluded.iter().any(|id| *id == cand.id) {
            return false;
        }
        let LaneKind::Vertex {
            project_id,
            location,
            api_key: Some(key),
            credentials_file: None,
            ..
        } = &cand.kind
        else {
            return false;
        };
        let cand_project = project_id.trim();
        if !cand_project.is_empty()
            && !failed_project.is_empty()
            && !cand_project.eq_ignore_ascii_case(failed_project)
        {
            return false;
        }
        if eva_router::google_key_place(project_id, location).is_err() {
            return false;
        }
        if !vertex_model_for(cand, purpose).is_some_and(|m| m.eq_ignore_ascii_case(wanted)) {
            return false;
        }
        usable_api_key(key, home)
    })?;
    Some((chosen, wanted))
}

fn apply_original_constraints(lane: &mut Lane, failed: &Lane, wanted: &str) {
    lane.read_only |= failed.read_only;
    lane.limits.timeout_secs = match (failed.limits.timeout_secs, lane.limits.timeout_secs) {
        (0, n) | (n, 0) => n,
        (a, b) => a.min(b),
    };
    lane.limits.max_output_tokens =
        match (failed.limits.max_output_tokens, lane.limits.max_output_tokens) {
            (Some(orig), Some(cand)) => Some(orig.min(cand)),
            (orig, cand) => orig.or(cand),
        };
    lane.limits.thinking_headroom_tokens = failed.limits.thinking_headroom_tokens;
    let level = failed.limits.thinking_level.trim();
    lane.limits.thinking_level = if level.is_empty() || level.eq_ignore_ascii_case("default") {
        String::new()
    } else {
        eva_router::clamp_effort(eva_router::gemini_effort_levels(wanted), level).to_string()
    };
}

/// Find an enabled, usable, non-excluded API-key Vertex lane for the exact same Google model as
/// `failed`, carrying over `failed`'s limits, read-only protection, and effort.
///
/// Never crosses providers or projects, never picks another model, never uses a disabled,
/// unusable, or excluded lane, and never relaxes `read_only`. Clones only the single chosen lane.
pub fn stand_in<'a>(
    failed: &Lane,
    purpose: ModelPurpose,
    candidates: impl IntoIterator<Item = &'a Lane>,
    excluded: &[&str],
) -> Option<Lane> {
    let (chosen, wanted) = find_stand_in(failed, purpose, candidates, excluded)?;
    let mut lane = chosen.clone();
    apply_original_constraints(&mut lane, failed, wanted);
    Some(lane)
}

/// Whether an enabled, usable API-key lane stands in for `failed`'s exact model.
pub fn has_stand_in<'a>(
    failed: &Lane,
    purpose: ModelPurpose,
    candidates: impl IntoIterator<Item = &'a Lane>,
    excluded: &[&str],
) -> bool {
    find_stand_in(failed, purpose, candidates, excluded).is_some()
}

/// Turn a model ID such as `gemini-4-neon` into its readable name `Gemini 4 Neon`.
pub fn readable_model_name(id: &str) -> String {
    let trimmed = id.trim();
    if trimmed.contains(char::is_whitespace) {
        return trimmed.to_string();
    }
    let bare = trimmed
        .rsplit('/')
        .next()
        .unwrap_or(trimmed)
        .split(':')
        .next()
        .unwrap_or_default();
    let mut name = String::new();
    for part in bare.split(['-', '_']).filter(|p| !p.is_empty()) {
        let (big, digits) = (
            part.to_uppercase(),
            part.chars().take_while(char::is_ascii_digit).count(),
        );
        if digits == 1 && name.ends_with(|c: char| c.is_ascii_digit()) {
            name.push('.');
        } else if !name.is_empty() {
            name.push(if name == "GPT" { '-' } else { ' ' });
        }
        let size = digits > 0 && &big[digits..] == "B";
        if size || ["GPT", "GLM", "OSS"].iter().any(|word| big.starts_with(word)) {
            name.push_str(&big);
        } else {
            name.extend(
                part.chars()
                    .take(1)
                    .flat_map(char::to_uppercase)
                    .chain(part.chars().skip(1)),
            );
        }
    }
    if name.is_empty() { trimmed.to_string() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_router::LaneLimits;

    fn vertex(id: &str, model: &str, key: Option<&str>, enabled: bool) -> Lane {
        Lane {
            id: id.into(),
            label: id.into(),
            enabled,
            kind: LaneKind::Vertex {
                project_id: if key.is_some() { String::new() } else { "demo-project".into() },
                location: "global".into(),
                model: model.into(),
                fast_model: String::new(),
                api_key: key.map(ApiKey::new),
                credentials_file: None,
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        }
    }

    #[test]
    fn only_a_personal_sign_in_can_change_to_an_api_key() {
        let mut service = vertex("service", "demo-model", None, true);
        let key = vertex("key", "demo-model", Some("demo-value"), true);
        if let LaneKind::Vertex { credentials_file, .. } = &mut service.kind {
            *credentials_file = Some("account.json".into());
        }
        assert!(stand_in(&service, ModelPurpose::Reasoning, [&key], &[]).is_none());
        assert!(!has_stand_in(&service, ModelPurpose::Reasoning, [&key], &[]));
    }

    #[test]
    fn stand_in_picks_only_enabled_non_excluded_same_model_key_lane() {
        let adc = vertex("adc", "gemini-4-neon", None, true);
        let disabled = vertex("off-key", "gemini-4-neon", Some("k1"), false);
        let other_model = vertex("carbon-key", "gemini-4-carbon", Some("k2"), true);
        let openai = Lane {
            id: "openai".into(),
            label: "OpenAI".into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: "http://127.0.0.1:8080/v1".into(),
                model: "gemini-4-neon".into(),
                api_key: "k3".into(),
                service: String::new(),
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        };
        let empty_key = vertex("empty-key", "gemini-4-neon", Some(""), true);
        let excluded_key = vertex("excl-key", "gemini-4-neon", Some("k4"), true);
        let good_key = vertex("good-key", "gemini-4-neon", Some("k5"), true);

        let all = [&disabled, &other_model, &openai, &empty_key, &excluded_key, &good_key];
        let found = stand_in(&adc, ModelPurpose::Reasoning, all, &["excl-key"]).unwrap();
        assert_eq!(found.id, "good-key");

        // A key lane itself never falls back again.
        assert!(stand_in(&good_key, ModelPurpose::Reasoning, all, &[]).is_none());
        // No stand-in when only disabled/excluded/other-model/other-provider lanes exist.
        assert!(stand_in(&adc, ModelPurpose::Reasoning, [&disabled, &other_model, &openai, &empty_key], &[]).is_none());
    }

    #[test]
    fn dead_google_signin_excludes_http_and_timeout_errors() {
        let reauth: HarnessError = VertexError::AuthExpired.into();
        let missing: HarnessError = VertexError::GcloudMissing.into();
        let rate = HarnessError::ModelHttp { status: 429, body: String::new() };
        let server = HarnessError::ModelHttp { status: 503, body: String::new() };
        let silent: HarnessError = VertexError::Silent { what: "timed out".into(), begun: false }.into();

        assert!(is_dead_google_signin(&reauth) && notice(&reauth) == Some(REAUTH_STAND_IN));
        assert!(is_dead_google_signin(&missing) && notice(&missing) == Some(GCLOUD_MISSING_STAND_IN));
        assert!(!is_dead_google_signin(&rate));
        assert!(!is_dead_google_signin(&server));
        assert!(!is_dead_google_signin(&silent));
    }

    #[test]
    fn stand_in_preserves_original_limits_read_only_effort_and_project() {
        let mut adc = vertex("adc", "gemini-4-neon", None, true);
        adc.read_only = true;
        adc.limits = LaneLimits {
            timeout_secs: 180,
            max_output_tokens: Some(1024),
            thinking_headroom_tokens: 512,
            thinking_level: "low".into(),
        };

        let mut other_project = vertex("other-proj-key", "gemini-4-neon", Some("k-other"), true);
        if let LaneKind::Vertex { project_id, .. } = &mut other_project.kind {
            *project_id = "other-project".into();
        }
        let mut bad_place = vertex("bad-place-key", "gemini-4-neon", Some("k-place"), true);
        if let LaneKind::Vertex { location, .. } = &mut bad_place.kind {
            *location = "us-central1".into();
        }
        let bad_key = vertex("bad-key", "gemini-4-neon", Some("bad key\n"), true);

        let mut good_key = vertex("good-key", "gemini-4-neon", Some("k-good"), true);
        good_key.limits = LaneLimits {
            timeout_secs: 240,
            max_output_tokens: Some(4096),
            thinking_headroom_tokens: 8192,
            thinking_level: "xhigh".into(),
        };

        let all = [&other_project, &bad_place, &bad_key, &good_key];
        assert!(has_stand_in(&adc, ModelPurpose::Reasoning, all, &[]));
        assert!(!has_stand_in(
            &adc,
            ModelPurpose::Reasoning,
            [&other_project, &bad_place, &bad_key],
            &[],
        ));

        let chosen = stand_in(&adc, ModelPurpose::Reasoning, all, &[]).unwrap();
        assert_eq!(chosen.id, "good-key");
        assert!(chosen.read_only);
        assert_eq!(chosen.limits.timeout_secs, 180);
        assert_eq!(chosen.limits.max_output_tokens, Some(1024));
        assert_eq!(chosen.limits.thinking_headroom_tokens, 512);
        assert_eq!(chosen.limits.thinking_level, "low");

        let mut shorter = good_key.clone();
        shorter.limits.timeout_secs = 45;
        let limited = stand_in(&adc, ModelPurpose::Reasoning, [&shorter], &[]).unwrap();
        assert_eq!(limited.limits.timeout_secs, 45);

        // Same project with a regional location is allowed.
        let mut same_project = vertex("same-proj-key", "gemini-4-neon", Some("k-same"), true);
        if let LaneKind::Vertex { project_id, location, .. } = &mut same_project.kind {
            *project_id = "demo-project".into();
            *location = "us-central1".into();
        }
        assert_eq!(
            stand_in(&adc, ModelPurpose::Reasoning, [&same_project], &[]).unwrap().id,
            "same-proj-key"
        );

        // Default effort on original lane must not inherit candidate's high effort, and candidate's
        // tighter output cap is never relaxed.
        let mut default_adc = vertex("adc-default", "gemini-4-neon", None, true);
        default_adc.limits.max_output_tokens = None;
        let chosen_default = stand_in(&default_adc, ModelPurpose::Reasoning, [&good_key], &[]).unwrap();
        assert_eq!(chosen_default.limits.thinking_level, "");
        assert_eq!(chosen_default.limits.max_output_tokens, Some(4096));
    }

    #[test]
    fn setup_notice_covers_dead_google_signin_only() {
        let reauth = LaneModelError::Vertex(VertexError::AuthExpired);
        let tok_reauth = LaneModelError::Vertex(VertexError::Token(TokenError::AuthExpired));
        let missing = LaneModelError::Vertex(VertexError::GcloudMissing);
        let tok_missing = LaneModelError::Vertex(VertexError::Token(TokenError::CommandNotFound(
            "gcloud".into(),
        )));
        let cfg_err = LaneModelError::Vertex(VertexError::Config("missing project".into()));
        let key_err = LaneModelError::Vertex(VertexError::Key(eva_router::GOOGLE_KEY_MISSING));
        let invalid = LaneModelError::InvalidConfig {
            lane_id: "x".into(),
            message: "bad".into(),
        };

        assert_eq!(setup_notice(&reauth), Some(REAUTH_STAND_IN));
        assert!(is_dead_setup(&reauth));
        assert_eq!(setup_notice(&tok_reauth), Some(REAUTH_STAND_IN));
        assert!(is_dead_setup(&tok_reauth));
        assert_eq!(setup_notice(&missing), Some(GCLOUD_MISSING_STAND_IN));
        assert!(is_dead_setup(&missing));
        assert_eq!(setup_notice(&tok_missing), Some(GCLOUD_MISSING_STAND_IN));
        assert!(is_dead_setup(&tok_missing));
        assert_eq!(setup_notice(&cfg_err), None);
        assert!(!is_dead_setup(&cfg_err));
        assert_eq!(setup_notice(&key_err), None);
        assert!(!is_dead_setup(&key_err));
        assert_eq!(setup_notice(&invalid), None);
        assert!(!is_dead_setup(&invalid));
    }

    fn vertex_key_file(id: &str, model: &str, path: impl AsRef<Path>, enabled: bool) -> Lane {
        Lane {
            id: id.into(),
            label: id.into(),
            enabled,
            kind: LaneKind::Vertex {
                project_id: String::new(),
                location: "global".into(),
                model: model.into(),
                fast_model: String::new(),
                api_key: Some(ApiKey::from_file(path.as_ref())),
                credentials_file: None,
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        }
    }

    #[test]
    fn vanished_key_file_is_skipped_and_next_eligible_key_stands_in() {
        let dir = tempfile::tempdir().unwrap();
        let first_path = dir.path().join("first.key");
        let second_path = dir.path().join("second.key");
        let empty_path = dir.path().join("empty.key");
        std::fs::write(&first_path, "demo-file-key-1\n").unwrap();
        std::fs::write(&second_path, "demo-file-key-2\n").unwrap();
        std::fs::write(&empty_path, "").unwrap();

        let mut adc = vertex("adc", "gemini-4-neon", None, true);
        adc.read_only = true;
        adc.limits.timeout_secs = 45;

        let first = vertex_key_file("first-file-key", "gemini-4-neon", &first_path, true);
        assert!(has_stand_in(&adc, ModelPurpose::Reasoning, [&first], &[]));
        assert_eq!(
            stand_in(&adc, ModelPurpose::Reasoning, [&first], &[]).unwrap().id,
            "first-file-key"
        );

        // Once the configured file vanishes, it must not claim a stand-in exists.
        std::fs::remove_file(&first_path).unwrap();
        assert!(!has_stand_in(&adc, ModelPurpose::Reasoning, [&first], &[]));
        assert!(stand_in(&adc, ModelPurpose::Reasoning, [&first], &[]).is_none());

        // Ineligible candidates before the real backup must still be rejected.
        let mut other_project =
            vertex_key_file("other-proj-file", "gemini-4-neon", &second_path, true);
        if let LaneKind::Vertex { project_id, .. } = &mut other_project.kind {
            *project_id = "other-project".into();
        }
        let same_id = vertex_key_file("adc", "gemini-4-neon", &second_path, true);
        let excluded_file = vertex_key_file("excl-file-key", "gemini-4-neon", &second_path, true);
        let mut mixed_sa = vertex_key_file("mixed-sa", "gemini-4-neon", &second_path, true);
        if let LaneKind::Vertex { credentials_file, .. } = &mut mixed_sa.kind {
            *credentials_file = Some(dir.path().join("account.json"));
        }
        let dir_key = vertex_key_file("dir-key", "gemini-4-neon", dir.path(), true);
        let empty_key = vertex_key_file("empty-file-key", "gemini-4-neon", &empty_path, true);
        let second_file = vertex_key_file("second-file-key", "gemini-4-neon", &second_path, true);
        let inline_backup = vertex("inline-backup", "gemini-4-neon", Some("demo-inline-2"), true);

        let all = [
            &first,
            &other_project,
            &same_id,
            &excluded_file,
            &mixed_sa,
            &dir_key,
            &empty_key,
            &second_file,
            &inline_backup,
        ];
        assert!(has_stand_in(&adc, ModelPurpose::Reasoning, all, &["excl-file-key"]));
        let chosen = stand_in(&adc, ModelPurpose::Reasoning, all, &["excl-file-key"]).unwrap();
        assert_eq!(chosen.id, "second-file-key");
        assert!(chosen.read_only);
        assert_eq!(chosen.limits.timeout_secs, 45);

        // If the second key file also vanishes, a later working inline key is chosen.
        std::fs::remove_file(&second_path).unwrap();
        let fallback = stand_in(&adc, ModelPurpose::Reasoning, all, &["excl-file-key"]).unwrap();
        assert_eq!(fallback.id, "inline-backup");

        // Service-account lanes still never fall back to an API key.
        let mut service = vertex("service", "gemini-4-neon", None, true);
        if let LaneKind::Vertex { credentials_file, .. } = &mut service.kind {
            *credentials_file = Some(dir.path().join("account.json"));
        }
        assert!(!has_stand_in(&service, ModelPurpose::Reasoning, [&inline_backup], &[]));
    }

    #[test]
    fn file_backed_key_expands_home_and_checks_metadata_without_reading_contents() {
        let home = tempfile::tempdir().unwrap();
        let key_dir = home.path().join("keys");
        std::fs::create_dir_all(&key_dir).unwrap();
        let key_file = key_dir.join("demo.key");
        // Two lines would fail key parsing if contents were read during availability checks.
        std::fs::write(&key_file, "placeholder-line-1\nplaceholder-line-2\n").unwrap();

        let adc = vertex("adc", "gemini-4-neon", None, true);
        let tilde_lane = vertex_key_file("tilde-key", "gemini-4-neon", "~/keys/demo.key", true);
        let home_dir_lane = vertex_key_file("home-dir-key", "gemini-4-neon", "~", true);
        let empty_path_lane = vertex_key_file("empty-path-key", "gemini-4-neon", "", true);

        let found = find_stand_in_with_home(
            &adc,
            ModelPurpose::Reasoning,
            [&home_dir_lane, &empty_path_lane, &tilde_lane],
            &[],
            Some(home.path()),
        );
        assert_eq!(found.map(|(lane, _)| lane.id.as_str()), Some("tilde-key"));

        std::fs::remove_file(&key_file).unwrap();
        let gone = find_stand_in_with_home(
            &adc,
            ModelPurpose::Reasoning,
            [&home_dir_lane, &empty_path_lane, &tilde_lane],
            &[],
            Some(home.path()),
        );
        assert!(gone.is_none());
    }

    #[test]
    fn readable_model_name_formats_gemini_ids() {
        assert_eq!(readable_model_name("gemini-4-neon"), "Gemini 4 Neon");
        assert_eq!(readable_model_name("Gemini 4 Neon"), "Gemini 4 Neon");
    }
}
