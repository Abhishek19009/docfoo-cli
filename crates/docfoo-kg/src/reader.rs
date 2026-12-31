use crate::graph::{Entity, SectionInfo};
use crate::store::StoreError;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The primary (first) section of an entity plus that section's topic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityPrimary {
    pub section: String,
    pub topic: Option<String>,
}

pub trait GraphReader {
    fn noise_floor(&self) -> Result<Option<f64>, StoreError>;

    fn entity(&self, id: &str) -> Result<Option<Entity>, StoreError>;

    fn section(&self, title: &str) -> Result<Option<SectionInfo>, StoreError>;

    fn bm25_entity_search(&self, query: &str, k: usize) -> Result<Vec<(String, f64)>, StoreError>;

    fn bm25_section_search(&self, query: &str, k: usize) -> Result<Vec<(String, f64)>, StoreError>;

    fn bm25_concept_search(&self, query: &str, k: usize) -> Result<Vec<(String, f64)>, StoreError>;

    fn concept_shortlist(&self, query: &str, k: usize) -> Result<Vec<String>, StoreError>;

    /// Sorted, deduplicated neighbor ids per requested entity id.
    fn neighbors(&self, ids: &[String]) -> Result<HashMap<String, Vec<String>>, StoreError>;

    fn relations_among(
        &self,
        ids: &HashSet<String>,
        limit: usize,
    ) -> Result<Vec<(String, String, String)>, StoreError>;

    fn entity_primaries(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, EntityPrimary>, StoreError>;

    fn resolve_section_fragment(&self, fragment: &str) -> Result<Option<String>, StoreError>;

    fn locate_direct_sections(
        &self,
        query: &str,
        max_sections: usize,
    ) -> Result<Vec<String>, StoreError>;

    fn stored_docs(&self) -> Result<BTreeMap<String, Option<String>>, StoreError>;
}
