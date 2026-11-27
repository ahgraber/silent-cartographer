//! The semantic-engine port: the backend contract for producing a project's symbols and
//! occurrences, plus the engine-neutral model those backends emit.
//!
//! The mandatory contract is the intersection every backend (batch SCIP now, live LSP later) can
//! satisfy: produce symbols with resolved descriptors and role-classified occurrences carrying
//! mappable ranges, plus analyzer provenance. Capabilities only some backends offer are exposed as
//! queryable feature detection ([`Capabilities`]), never assumed.
//!
//! What this module calls a "backend" is the semantic oracle referenced by the graph and identity
//! layers' docs, paired there with the syntax oracle.

pub mod capabilities;
pub mod conformance;
pub mod fixture;
pub mod model;
pub mod probe;
pub mod python_adapter;
pub mod rust_adapter;
pub mod scip;

pub use capabilities::Capabilities;
pub use model::{
    AnalyzerProvenance, EnvironmentFacts, ExtractedIndex, ExtractedOccurrence, ExtractedSymbol, OccurrenceRole,
    PositionEncoding, SourceDocument, SourceRange, SymbolClass, SymbolKind, UnreadableOccurrence,
};

use thiserror::Error;

/// An error a semantic backend can return while producing an index.
///
/// Each variant's text is a complete message naming its tool and next step; `Display` adds no prefix.
#[derive(Debug, Error)]
pub enum SemanticError {
    /// The backend could not analyze the project.
    #[error("{0}")]
    Analysis(String),
    /// The backend's tool was not available in the environment.
    #[error("{0}")]
    Unavailable(String),
    /// A bounded probe of the backend's tool (a version/readiness check) did not respond within the
    /// deadline — the tool is present but unresponsive, distinct from missing.
    #[error("{0}")]
    Timeout(String),
    /// The project's interpreter environment could not be resolved well enough to produce a
    /// faithful index — a typed refusal naming the remedy, never a silent fallback to a system
    /// interpreter.
    #[error("{0}")]
    Environment(String),
    /// The index holds symbol occurrences but none carries a position this release can read, so
    /// nothing in it can be placed in a source file.
    #[error(
        "{analyzer_name} {analyzer_version} wrote an index whose occurrence positions this c10r release cannot read, because no occurrence carries a position in `typed_range` or `range` that it understands, so no index was built. Upgrade c10r to a release that reads this encoding."
    )]
    UnreadablePositions {
        analyzer_name: String,
        analyzer_version: String,
    },
    /// The indexer refused a workspace file it cannot name a module for. The remedy states the
    /// configuration change that excludes the file, so a caller can assert the refusal without
    /// matching message text.
    #[error("the indexer refused {}: {remedy}", path.display())]
    RejectedFile { path: std::path::PathBuf, remedy: String },
}

/// The backend contract floor: the intersection every semantic backend must satisfy.
///
/// A backend is usable through this port if and only if it satisfies the contract in full, verified
/// by the [`conformance`] suite. The Rust adapter is the exemplar implementation.
pub trait SemanticEngine {
    /// The analyzer's identity and version, recorded as provenance of every index it produces.
    fn provenance(&self) -> AnalyzerProvenance;

    /// The optional capabilities this backend declares. Callers query this before relying on any
    /// capability the contract floor does not mandate.
    fn capabilities(&self) -> Capabilities;

    /// Analyze the project rooted at `project_root` and produce its symbols and occurrences.
    ///
    /// Every produced symbol carries a resolved descriptor (or is classified local/external), and
    /// every occurrence is role-classified and carries a range that maps unambiguously to a file
    /// position via the owning document's declared position encoding. An in-workspace symbol with
    /// more than one definition occurrence is split one symbol per definition before this method
    /// returns, so callers can rely on at most one definition occurrence per returned symbol.
    ///
    /// Returns [`SemanticError::Unavailable`] when the backend's tool could not be invoked at all,
    /// [`SemanticError::Analysis`] when an invoked tool failed to produce a usable index, and
    /// [`SemanticError::Environment`] when the project's interpreter environment could not be
    /// resolved well enough to produce a faithful index — a typed refusal naming the remedy, never a
    /// silent fallback to a system interpreter.
    fn analyze(&self, project_root: &std::path::Path) -> Result<ExtractedIndex, SemanticError>;
}
