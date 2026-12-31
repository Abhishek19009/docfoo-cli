pub mod build;
pub mod config;
pub mod corpus;
pub mod decision;
pub mod expand;
pub mod extract;
pub mod graph;
pub mod llm;
pub mod query;
pub mod reader;
pub mod store;
#[cfg(test)]
pub mod test_support;
pub mod text;
pub mod tunables;

#[derive(Debug, thiserror::Error)]
pub enum KgError {
    #[error("preflight failed: {0}")]
    Preflight(String),
    #[error("extraction failed: {0}")]
    Extraction(String),
    #[error("LLM call failed: {0}")]
    Llm(#[from] llm::LlmError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("store error: {0}")]
    Store(#[from] store::StoreError),
    #[error("indexing was cancelled")]
    Cancelled,
}

impl KgError {
    pub fn from_llm(e: llm::LlmError) -> Self {
        match e {
            llm::LlmError::Cancelled => KgError::Cancelled,
            other => KgError::Llm(other),
        }
    }
}
