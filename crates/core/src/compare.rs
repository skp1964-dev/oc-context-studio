//! Fast fixed-prompt estimate vs native-measured context comparison.

use crate::inventory::Inventory;
use crate::profile::{Budget, Profile};
use crate::workspace::{
    ContextBucket, ContextCacheTotals, ContextPrompt, ContextStep, ContextUsage,
};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    pub profile: String,
    pub model: Option<String>,
    /// Window saved in the profile (used by the estimate).
    pub configured_window: usize,
    /// Native session window, falling back to cached native model metadata.
    pub native_window: Option<usize>,
    pub native_window_source: Option<String>,
    pub native_window_percent: Option<f32>,
    pub native_model: Option<crate::inventory::NativeModel>,
    pub estimate: Budget,
    pub native_tools: usize,
    pub native_skills: usize,
    pub session: Option<SessionComparison>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionComparison {
    pub session_id: String,
    pub prompt_source: String,
    pub prompt: ContextPrompt,
    /// Native system + tool prompt tokens, from the context usage endpoint.
    pub prompt_tokens: usize,
    pub system_tokens: usize,
    pub tools_tokens: usize,
    pub estimated_total: usize,
    pub window_limit: usize,
    pub window_measured: usize,
    pub compaction_trigger: Option<usize>,
    pub reserve: Option<usize>,
    /// `estimate.total - native prompt`, positive when the estimate is high.
    pub delta: Delta,
    pub last_step: Option<ContextStep>,
    pub cache_session: ContextCacheTotals,
    pub buckets: Vec<ContextBucket>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Delta {
    pub estimate: usize,
    pub native: usize,
    pub difference: i64,
    pub percent: Option<f32>,
}

impl Delta {
    fn new(estimate: usize, native: usize) -> Self {
        let difference = estimate as i64 - native as i64;
        let percent = if native == 0 {
            None
        } else {
            Some(difference as f32 / native as f32 * 100.0)
        };
        Self {
            estimate,
            native,
            difference,
            percent,
        }
    }
}

pub fn compare(
    profile: &Profile,
    inventory: &Inventory,
    usage: Option<&ContextUsage>,
) -> Comparison {
    let estimate = profile.budget(inventory);
    let native_model = profile.model.as_deref().and_then(|model| {
        inventory
            .native_models
            .iter()
            .find(|item| item.matches(model))
            .cloned()
    });
    let native_model_window = native_model
        .as_ref()
        .map(|model| model.context)
        .filter(|window| *window > 0);

    let mut warnings = Vec::new();
    if profile.model.is_none() {
        warnings.push("profile has no model; native model metadata is unavailable".into());
    } else if native_model.is_none() {
        warnings.push(
            "native model metadata is unavailable; run `ocstudio-cli scan --native` with the model configured"
                .into(),
        );
    }

    let session = usage.map(|usage| {
        let system_tokens = usage.prompt.system.iter().map(|part| part.tokens).sum();
        let tools_tokens = usage.prompt.tools.iter().map(|part| part.tokens).sum();
        let prompt_tokens = system_tokens + tools_tokens;
        SessionComparison {
            session_id: usage.session_id.clone(),
            prompt_source: usage.prompt.source.clone(),
            prompt: usage.prompt.clone(),
            prompt_tokens,
            system_tokens,
            tools_tokens,
            estimated_total: usage.estimated_total,
            window_limit: usage.window.limit,
            window_measured: usage.window.measured,
            compaction_trigger: usage.window.compaction_trigger,
            reserve: usage.window.reserve,
            delta: Delta::new(estimate.total, prompt_tokens),
            last_step: usage.steps.last().cloned(),
            cache_session: usage.cache.session.clone(),
            buckets: usage.buckets.clone(),
        }
    });

    let (native_window, native_window_source) = match session.as_ref() {
        Some(session) if session.window_limit > 0 => {
            (Some(session.window_limit), Some("session".to_string()))
        }
        _ => match native_model_window {
            Some(window) => (Some(window), Some("model metadata".to_string())),
            None => (None, None),
        },
    };
    let native_window_percent = native_window.map(|window| estimate.total as f32 / window as f32);
    if usage.is_none() {
        warnings.push(
            "no session supplied; the comparison shows the estimate and cached native metadata only"
                .into(),
        );
    }
    if usage.is_some_and(|usage| usage.prompt.source != "live") {
        warnings.push("native prompt is estimated rather than live".into());
    }
    if native_window.is_none() {
        warnings.push(
            "native context window is unavailable; the configured window is used for the estimate"
                .into(),
        );
    }

    Comparison {
        profile: profile.name.clone(),
        model: profile.model.clone(),
        configured_window: profile.model_context,
        native_window,
        native_window_source,
        native_window_percent,
        native_model,
        estimate,
        native_tools: inventory.native_tools.len(),
        native_skills: inventory.skills.len(),
        session,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::NativeTool;
    use crate::workspace::{
        ContextBucket, ContextCache, ContextPrompt, ContextPromptPart, ContextStep, ContextWindow,
    };

    fn inventory(models: Vec<crate::inventory::NativeModel>, tools: usize) -> Inventory {
        Inventory {
            skills: vec![],
            servers: vec![],
            providers: Vec::new(),
            policies: vec![],
            native_tools: (0..tools)
                .map(|index| NativeTool {
                    id: format!("tool_{index}"),
                    ..Default::default()
                })
                .collect(),
            native_models: models,
            instruction_files: vec![],
            instruction_tokens: 0,
            roots: vec![],
            config_path: None,
            warnings: vec![],
        }
    }

    fn profile() -> Profile {
        let mut profile = Profile::new("demo");
        profile.model = Some("test/model#high".into());
        profile.model_context = 128_000;
        profile
    }

    #[test]
    fn uses_native_model_window_without_a_session() {
        let inventory = inventory(
            vec![crate::inventory::NativeModel {
                provider: "test".into(),
                id: "model".into(),
                name: "Test Model".into(),
                context: 200_000,
                output: 32_000,
                ..Default::default()
            }],
            2,
        );
        let comparison = compare(&profile(), &inventory, None);
        assert_eq!(comparison.native_window, Some(200_000));
        assert_eq!(
            comparison.native_window_source.as_deref(),
            Some("model metadata")
        );
        assert_eq!(comparison.configured_window, 128_000);
        assert_eq!(comparison.native_tools, 2);
        assert!(comparison
            .warnings
            .iter()
            .any(|warning| warning.contains("no session")));
    }

    #[test]
    fn session_prompt_and_usage_are_compared() {
        let inventory = inventory(
            vec![crate::inventory::NativeModel {
                provider: "test".into(),
                id: "model".into(),
                context: 200_000,
                ..Default::default()
            }],
            1,
        );
        let usage = ContextUsage {
            session_id: "ses_test".into(),
            estimated_total: 5_000,
            window: ContextWindow {
                limit: 160_000,
                measured: 4_000,
                compaction_trigger: Some(120_000),
                reserve: Some(20_000),
                ..Default::default()
            },
            cache: ContextCache::default(),
            prompt: ContextPrompt {
                source: "live".into(),
                system: vec![ContextPromptPart {
                    label: "Base harness prompt".into(),
                    tokens: 100,
                    ..Default::default()
                }],
                tools: vec![
                    ContextPromptPart {
                        label: "read".into(),
                        tokens: 150,
                        ..Default::default()
                    },
                    ContextPromptPart {
                        label: "bash".into(),
                        tokens: 100,
                        ..Default::default()
                    },
                ],
            },
            buckets: vec![ContextBucket {
                id: "skills".into(),
                tokens: 200,
                count: 2,
                ..Default::default()
            }],
            steps: vec![ContextStep {
                seq: 1,
                prompt: 350,
                input: 300,
                output: 20,
                label: "step".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let comparison = compare(&profile(), &inventory, Some(&usage));
        assert_eq!(comparison.native_window, Some(160_000));
        assert_eq!(comparison.native_window_source.as_deref(), Some("session"));
        let session = comparison.session.expect("session comparison");
        assert_eq!(session.system_tokens, 100);
        assert_eq!(session.tools_tokens, 250);
        assert_eq!(session.prompt_tokens, 350);
        assert_eq!(session.prompt.tools.len(), 2);
        assert_eq!(session.delta.estimate, 2_500);
        assert_eq!(session.delta.native, 350);
        assert_eq!(session.delta.difference, 2_150);
        assert_eq!(session.last_step.as_ref().map(|step| step.seq), Some(1));
        assert_eq!(session.estimated_total, 5_000);
        assert_eq!(session.buckets[0].id, "skills");
    }

    #[test]
    fn model_metadata_is_used_when_the_session_has_no_window() {
        let inventory = inventory(
            vec![crate::inventory::NativeModel {
                provider: "test".into(),
                id: "model".into(),
                context: 200_000,
                ..Default::default()
            }],
            0,
        );
        let usage = ContextUsage::default();
        let comparison = compare(&profile(), &inventory, Some(&usage));
        assert_eq!(comparison.native_window, Some(200_000));
        assert_eq!(
            comparison.native_window_source.as_deref(),
            Some("model metadata")
        );
    }
}
