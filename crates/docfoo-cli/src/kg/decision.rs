use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{json, Value};

use docfoo_kg::decision::{DecisionAnswer, DecisionClient, DecisionError, DecisionQuestion};
use docfoo_kg::tunables::QueryTunables;

pub const CAPABILITY: &str = "kg.decision-model/1";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Request-local configuration; never rewrites workspace settings or keys.
#[derive(Default)]
pub struct DecisionOverride {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub disabled: bool,
}
impl DecisionOverride {
    pub fn apply(&self, tunables: &mut QueryTunables) {
        if let Some(provider) = &self.provider {
            tunables.concept_provider = provider.clone();
        }
        if let Some(model) = &self.model {
            tunables.concept_model = model.trim().to_string();
        }
        if self.provider.is_some() || self.model.is_some() {
            tunables.concept_api_key.clear();
            tunables.enable_concept_routing = true;
        }
        if self.disabled {
            tunables.enable_concept_routing = false;
        }
    }
}

struct ProviderProfile {
    env_var: &'static str,
    endpoint: &'static str,
    default_model: &'static str,
}

fn profile(provider: &str) -> ProviderProfile {
    match provider.trim().to_lowercase().as_str() {
        "openrouter" => ProviderProfile {
            env_var: "OPENROUTER_API_KEY",
            endpoint: "https://openrouter.ai/api/v1/systemone",
            default_model: "typesafe/jev-1.13",
        },
        "typesafe" => ProviderProfile {
            env_var: "TYPESAFE_API_KEY",
            endpoint: "https://api.typesafe.ai/v1/systemone",
            default_model: "jev-1.13.0",
        },
        _ => ProviderProfile {
            env_var: "OPENCODE_API_KEY",
            endpoint: "https://opencode.ai/zen/v1/systemone",
            default_model: "jev-1.13-free",
        },
    }
}

/// [`DecisionClient`] backed by a System One provider.
pub struct SystemOneDecisionClient {
    agent: ureq::Agent,
    endpoint: String,
    api_key: String,
    model: String,
}

impl SystemOneDecisionClient {
    pub fn from_settings(tunables: &QueryTunables) -> Option<Self> {
        if !tunables.enable_concept_routing {
            return None;
        }
        let profile = profile(&tunables.concept_provider);
        let api_key = if tunables.concept_api_key.trim().is_empty() {
            std::env::var(profile.env_var).unwrap_or_default()
        } else {
            tunables.concept_api_key.trim().to_string()
        };
        if api_key.trim().is_empty() {
            return None;
        }
        let model = if tunables.concept_model.trim().is_empty() {
            profile.default_model.to_string()
        } else {
            tunables.concept_model.trim().to_string()
        };
        let agent = ureq::config::Config::builder()
            .timeout_per_call(Some(REQUEST_TIMEOUT))
            .http_status_as_error(false)
            .build()
            .new_agent();
        Some(Self {
            agent,
            endpoint: profile.endpoint.to_string(),
            api_key,
            model,
        })
    }
}

impl DecisionClient for SystemOneDecisionClient {
    fn decide(
        &self,
        state: &Value,
        questions: &BTreeMap<String, DecisionQuestion>,
        cancel: &AtomicBool,
    ) -> Result<BTreeMap<String, DecisionAnswer>, DecisionError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(DecisionError::Cancelled);
        }
        let body = json!({
            "model": self.model,
            "state": state,
            "questions": questions,
        });
        let payload = serde_json::to_string(&body)
            .map_err(|error| DecisionError::Failed(error.to_string()))?;
        let mut response = self
            .agent
            .post(&self.endpoint)
            .header("Authorization", &format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .send(payload.as_str())
            .map_err(|error| DecisionError::Transport(error.to_string()))?;
        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|error| DecisionError::Transport(error.to_string()))?;
        if cancel.load(Ordering::Relaxed) {
            return Err(DecisionError::Cancelled);
        }
        if !(200..300).contains(&status) {
            let snippet: String = text.chars().take(300).collect();
            return Err(DecisionError::Failed(format!("HTTP {status}: {snippet}")));
        }
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|error| DecisionError::Failed(format!("unreadable response: {error}")))?;
        let Some(answers) = parsed.get("answers").and_then(Value::as_object) else {
            return Err(DecisionError::Failed(
                "the response carried no answers".to_string(),
            ));
        };
        let mut out = BTreeMap::new();
        for (key, value) in answers {
            if let Ok(answer) = serde_json::from_value::<DecisionAnswer>(value.clone()) {
                out.insert(key.clone(), answer);
            }
        }
        Ok(out)
    }

    fn label(&self) -> String {
        self.model.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_override_selects_any_model_and_does_not_mutate_saved_settings() {
        let saved = QueryTunables {
            concept_provider: "typesafe".into(),
            concept_model: "old-model".into(),
            concept_api_key: "workspace-fixture-key".into(),
            enable_concept_routing: false,
            ..Default::default()
        };
        let mut request = saved.clone();
        DecisionOverride {
            provider: Some("openrouter".into()),
            model: Some("nace-ai/drex-v2".into()),
            disabled: false,
        }
        .apply(&mut request);
        assert_eq!(request.concept_provider, "openrouter");
        assert_eq!(request.concept_model, "nace-ai/drex-v2");
        assert!(request.concept_api_key.is_empty());
        assert!(request.enable_concept_routing);
        assert_eq!(saved.concept_model, "old-model");
        assert_eq!(saved.concept_api_key, "workspace-fixture-key");
        assert!(!saved.enable_concept_routing);
    }

    #[test]
    fn explicit_disable_wins_over_model_override_without_switching_models() {
        let mut request = QueryTunables::default();
        DecisionOverride {
            provider: Some("openrouter".into()),
            model: Some("microsoft/microsoft-decision-1".into()),
            disabled: true,
        }
        .apply(&mut request);
        assert!(!request.enable_concept_routing);
        assert_eq!(request.concept_model, "microsoft/microsoft-decision-1");
        assert!(SystemOneDecisionClient::from_settings(&request).is_none());
    }

    #[test]
    fn no_override_preserves_standalone_cli_configuration() {
        let mut request = QueryTunables::default();
        let before = serde_json::to_value(&request).unwrap();
        DecisionOverride::default().apply(&mut request);
        assert_eq!(serde_json::to_value(&request).unwrap(), before);
    }
}
