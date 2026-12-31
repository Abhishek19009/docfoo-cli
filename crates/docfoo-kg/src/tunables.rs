use serde::{Deserialize, Serialize};

/// Graph-shaping settings for indexing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IndexSettings {
    /// Extra user instructions appended to the built-in extraction prompt.
    pub index_prompt: String,
    pub entity_types: Vec<String>,
    pub relations: Vec<String>,
    /// Max entities per section extraction call.
    pub max_entities_per_section: usize,
    /// Load-bearing items when a section is list-heavy.
    pub priority_entity_count: usize,
    pub vocab_fingerprint: String,
}

impl Default for IndexSettings {
    fn default() -> Self {
        IndexSettings {
            index_prompt: String::new(),
            entity_types: crate::config::ENTITY_TYPES.iter().map(|s| s.to_string()).collect(),
            relations: crate::config::RELATIONS.iter().map(|s| s.to_string()).collect(),
            max_entities_per_section: crate::config::MAX_ENTITIES_PER_SECTION,
            priority_entity_count: crate::config::PRIORITY_ENTITY_COUNT,
            vocab_fingerprint: String::new(),
        }
    }
}

impl IndexSettings {
    pub fn clamped(mut self) -> Self {
        self.max_entities_per_section = self.max_entities_per_section.clamp(1, 100);
        self.priority_entity_count =
            self.priority_entity_count.clamp(1, self.max_entities_per_section);
        self.entity_types = normalize_vocab(self.entity_types, &crate::config::ENTITY_TYPES);
        self.relations = normalize_vocab(self.relations, &crate::config::RELATIONS);
        self
    }
}

/// Retrieval + writing settings for KG queries.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QueryTunables {
    /// BM25 entity seeds kept (`SEED_POOL_K`).
    pub seed_pool_k: usize,
    /// Top-scored seeds that anchor graph traversal (`ANCHOR_K`).
    pub anchor_k: usize,
    pub hop_depth: usize,
    /// Section-vote weight of a node at hop h (`HOP_DECAY`).
    pub hop_decay: f64,
    /// Max new nodes expanded per node per hop (`NEIGHBOR_CAP`).
    pub neighbor_cap: usize,
    /// Fraction of ancestor votes the guide set must cover (`GUIDE_COVERAGE`).
    pub guide_coverage: f64,
    /// Guide cap for deep queries (`MAX_GUIDES`).
    pub max_guides: usize,
    /// Guide cap for simple queries (`MAX_GUIDES_SIMPLE`).
    pub max_guides_simple: usize,
    /// Entities picked per guide topic (`DESCENT_PICK_MAX`).
    pub descent_pick_max: usize,
    pub evidence_char_budget: usize,
    pub evidence_budget_unlimited: bool,
    pub enable_query_expansion: bool,
    /// Boost scale relative to the BM25 probe score (`EXPANSION_WEIGHT`).
    pub expansion_weight: f64,
    pub locator_max_sections: usize,
    pub evidence_relevance_sort: bool,
    pub relevance_search_k: usize,
    pub expansion_max_terms: usize,
    pub enable_concept_routing: bool,
    pub concept_batch_max: usize,
    pub concept_candidate_k: usize,
    /// Minimum probability for a concept to seed the query.
    pub concept_min_prob: f64,
    /// Hard cap on routed concepts per query.
    pub concept_max_picks: usize,
    pub concept_provider: String,
    pub concept_model: String,
    pub concept_api_key: String,
    pub escalate_floor_ratio: f64,
    pub seed_escalate_min_count: usize,
    pub reasoning: bool,
}

impl Default for QueryTunables {
    fn default() -> Self {
        QueryTunables {
            seed_pool_k: 12,
            anchor_k: 5,
            hop_depth: 2,
            hop_decay: 0.5,
            neighbor_cap: 15,
            guide_coverage: 0.8,
            max_guides: 3,
            max_guides_simple: 2,
            descent_pick_max: 8,
            evidence_char_budget: 40_000,
            evidence_budget_unlimited: true,
            enable_query_expansion: true,
            expansion_weight: 0.35,
            locator_max_sections: 6,
            evidence_relevance_sort: true,
            relevance_search_k: 25,
            enable_concept_routing: true,
            expansion_max_terms: 8,
            concept_batch_max: 200,
            concept_candidate_k: 200,
            concept_min_prob: 0.35,
            concept_max_picks: 5,
            concept_provider: "opencode".to_string(),
            concept_model: String::new(),
            concept_api_key: String::new(),
            escalate_floor_ratio: 1.1,
            seed_escalate_min_count: 3,
            reasoning: false,
        }
    }
}

impl QueryTunables {
    pub fn clamped(mut self) -> Self {
        let c = |v: &mut usize, lo, hi| *v = (*v).clamp(lo, hi);
        c(&mut self.seed_pool_k, 1, 100);
        c(&mut self.anchor_k, 1, self.seed_pool_k);
        self.hop_depth = self.hop_depth.clamp(0, 6);
        if !(0.0..=1.0).contains(&self.hop_decay) { self.hop_decay = 0.5; }
        c(&mut self.neighbor_cap, 1, 200);
        if !(0.0..=1.0).contains(&self.guide_coverage) { self.guide_coverage = 0.8; }
        c(&mut self.max_guides, 1, 20);
        c(&mut self.max_guides_simple, 1, self.max_guides);
        c(&mut self.descent_pick_max, 1, 100);
        c(&mut self.evidence_char_budget, 1_000, 10_000_000);
        let cf = |v: &mut f64, lo, hi| *v = v.clamp(lo, hi);
        cf(&mut self.expansion_weight, 0.0, 10.0);
        c(&mut self.locator_max_sections, 0, 50);
        c(&mut self.relevance_search_k, 1, 500);
        c(&mut self.concept_batch_max, 1, 500);
        c(&mut self.concept_candidate_k, 20, 2_000);
        cf(&mut self.concept_min_prob, 0.0, 1.0);
        c(&mut self.concept_max_picks, 1, 20);
        self.concept_provider = match self.concept_provider.trim().to_lowercase().as_str() {
            "openrouter" => "openrouter".to_string(),
            "typesafe" => "typesafe".to_string(),
            _ => "opencode".to_string(),
        };
        self.concept_model = self.concept_model.trim().to_string();
        self.concept_api_key = self.concept_api_key.trim().to_string();
        c(&mut self.expansion_max_terms, 1, 50);
        if self.escalate_floor_ratio < 0.0 { self.escalate_floor_ratio = 1.1; }
        c(&mut self.seed_escalate_min_count, 1, 100);
        self
    }
}

/// Both groups as persisted in `db/kg-settings.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct KgSettings {
    pub index: IndexSettings,
    pub query: QueryTunables,
}

impl KgSettings {
    pub fn clamped(self) -> Self {
        KgSettings {
            index: self.index.clamped(),
            query: self.query.clamped(),
        }
    }
}

fn normalize_vocab(mut v: Vec<String>, fallback: &[&str]) -> Vec<String> {
    v = v.into_iter()
        .map(|s| s.trim().to_uppercase())
        .filter(|s| !s.is_empty())
        .collect();
    v.sort();
    v.dedup();
    if v.is_empty() {
        v = fallback.iter().map(|s| s.to_string()).collect();
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_json_gets_defaults() {
        let t: QueryTunables = serde_json::from_str(r#"{"hopDepth":3}"#).unwrap();
        assert_eq!(t.hop_depth, 3);
        assert_eq!(t.seed_pool_k, 12);
        assert!(!t.reasoning);
        assert!(t.evidence_budget_unlimited);
    }

    #[test]
    fn clamp_sanity() {
        let t = QueryTunables { seed_pool_k: 0, anchor_k: 99, hop_decay: 7.0, ..Default::default() };
        let t = t.clamped();
        assert_eq!(t.seed_pool_k, 1);
        assert_eq!(t.anchor_k, 1); // anchor <= pool
        assert_eq!(t.hop_decay, 0.5);

        let i = IndexSettings { max_entities_per_section: 0, priority_entity_count: 99, ..Default::default() };
        let i = i.clamped();
        assert_eq!(i.max_entities_per_section, 1);
        assert_eq!(i.priority_entity_count, 1);
    }

    #[test]
    fn camel_case_roundtrip() {
        let t = QueryTunables::default();
        let v = serde_json::to_value(&t).unwrap();
        assert!(v.get("seedPoolK").is_some());
        assert!(v.get("evidenceBudgetUnlimited").is_some());
        let back: QueryTunables = serde_json::from_value(v).unwrap();
        assert_eq!(back.seed_pool_k, t.seed_pool_k);
    }

    #[test]
    fn nested_shape_roundtrip() {
        let s = KgSettings::default();
        let v = serde_json::to_value(&s).unwrap();
        assert!(v.get("index").is_some());
        assert!(v.get("query").is_some());
        assert_eq!(v["index"]["maxEntitiesPerSection"], 12);
        assert_eq!(v["query"]["seedPoolK"], 12);
        let back: KgSettings = serde_json::from_value(v).unwrap();
        assert_eq!(back.index.max_entities_per_section, 12);
        assert_eq!(back.query.seed_pool_k, 12);
    }
}
