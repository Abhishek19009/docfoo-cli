use crate::text::tokenize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entity {
    pub id: String,
    pub name: String,
    pub etype: String,
    pub desc: String,
    pub sections: Vec<String>,
    pub source_doc: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relation {
    pub source: String,
    pub target: String,
    pub rel: String,
    /// Anchor section this triple was extracted from.
    pub section: String,
    pub source_doc: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Concept {
    pub name: String,
    pub summary: String,
    pub terms: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SectionInfo {
    pub topic: Option<String>,
    pub entity_ids: Vec<String>,
    pub concept: Option<Concept>,
    pub text: String,
    pub source_doc: String,
    /// 1-based line of the section's first content line in the source file.
    pub start_line: usize,
    /// 1-based line of the section's last content line (inclusive).
    pub end_line: usize,
    pub content_hash: String,
    pub retry_pending: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TopicInfo {
    pub sections: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct KnowledgeGraph {
    pub entities: BTreeMap<String, Entity>,
    pub relations: Vec<Relation>,
    pub sections: BTreeMap<String, SectionInfo>,
    pub topics: BTreeMap<String, TopicInfo>,
    pub noise_floor: Option<f64>,
    pub source_hashes: BTreeMap<String, String>,
}

pub fn entity_text(e: &Entity) -> String {
    format!("{} {} {}", e.name, e.etype, e.desc)
}

pub fn concept_text(title: &str, info: &SectionInfo) -> String {
    let mut text = String::new();
    if let Some(concept) = &info.concept {
        text.push_str(&concept.name);
        text.push(' ');
        text.push_str(&concept.summary);
        text.push(' ');
        text.push_str(&concept.terms.join(" "));
    }
    if text.trim().is_empty() {
        text = title.to_string();
    }
    text
}

impl KnowledgeGraph {

    pub fn add_entity(&mut self, id: &str, name: &str, etype: &str, desc: &str,
                      section_title: &str, source_doc: Option<&str>) {
        if let Some(existing) = self.entities.get_mut(id) {
            if desc.len() > existing.desc.len() {
                existing.desc = desc.to_string();
            }
            if let Some(doc) = source_doc {
                if !existing.source_doc.iter().any(|d| d == doc) {
                    existing.source_doc.push(doc.to_string());
                }
            }
            if !existing.sections.iter().any(|s| s == section_title) {
                existing.sections.push(section_title.to_string());
            }
            return;
        }
        self.entities.insert(id.to_string(), Entity {
            id: id.to_string(),
            name: name.to_string(),
            etype: etype.to_string(),
            desc: desc.to_string(),
            sections: vec![section_title.to_string()],
            source_doc: source_doc.map(|d| vec![d.to_string()]).unwrap_or_default(),
        });
    }

    /// Append a relation unless its exact triple already exists.
    pub fn add_relation(&mut self, source: &str, target: &str, rel: &str,
                        section_title: &str, source_doc: Option<&str>) {
        let exists = self.relations.iter()
            .any(|r| r.source == source && r.target == target && r.rel == rel);
        if exists {
            return;
        }
        self.relations.push(Relation {
            source: source.to_string(),
            target: target.to_string(),
            rel: rel.to_string(),
            section: section_title.to_string(),
            source_doc: source_doc.map(str::to_string),
        });
    }

    /// Tokenizer used by tests and the dev fixtures.
    pub fn tokenize(&self, text: &str) -> Vec<String> {
        tokenize(text)
    }

    pub fn section_text(&self, title: &str, info: &SectionInfo) -> String {
        let names: String = info.entity_ids.iter()
            .filter_map(|id| self.entities.get(id))
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        format!("{title} {names} {}", info.text)
    }

    /// Adjacent entity ids sorted lexicographically for determinism.
    pub fn neighbors(&self, entity_id: &str) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for r in &self.relations {
            if r.source == entity_id {
                out.push(r.target.clone());
            } else if r.target == entity_id {
                out.push(r.source.clone());
            }
        }
        out.sort();
        out.dedup();
        out
    }
}
