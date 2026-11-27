//! Definition spans taken from the enclosing range a backend supplies.
//!
//! A definition with no declaration in the syntax tree, such as a function a macro generates, has
//! no span of its own to persist. When the backend supplies an enclosing range for the definition's
//! occurrence, that range stands in as the span.

use std::collections::HashMap;

use crate::identity::CanonicalId;
use crate::semantic::model::{ExtractedIndex, SymbolClass, SymbolKind};

use super::prepared::PreparedCorpus;
use super::range::{ByteSpan, range_to_span};

/// The definition spans taken from the backend, with a per-document lookup from a source offset to
/// the narrowest such span containing it.
#[derive(Default)]
pub(super) struct SuppliedSpans {
    spans: HashMap<CanonicalId, (String, ByteSpan)>,
    by_document: HashMap<String, DocumentSpans>,
}

/// One document's supplied spans, ordered by start, each with the position of the nearest span
/// that contains it.
#[derive(Default)]
struct DocumentSpans {
    ordered: Vec<(ByteSpan, CanonicalId, Option<usize>)>,
}

impl SuppliedSpans {
    /// The supplied spans of `index`'s persisted functions, methods, and types.
    ///
    /// `definitions` maps each persisted symbol to its aligned definition's document and name
    /// span. A symbol qualifies when no syntax declaration sits at its name span, the backend's
    /// range contains the name and is shared with no other persisted definition, and what remains
    /// after the range's leading comments still contains the name.
    pub(super) fn build(
        index: &ExtractedIndex,
        identities: &[Option<CanonicalId>],
        prepared: &PreparedCorpus,
        definitions: &HashMap<CanonicalId, (String, ByteSpan)>,
    ) -> Self {
        let ranges = enclosing_byte_ranges(index, prepared);
        let enclosing_of = |id: &CanonicalId| {
            let (document, name) = definitions.get(id)?;
            Some((document, *name, *ranges.get(document)?.get(name)?))
        };
        let mut sharing: HashMap<(&str, ByteSpan), usize> = HashMap::new();
        for id in definitions.keys() {
            if let Some((document, _, range)) = enclosing_of(id) {
                *sharing.entry((document.as_str(), range)).or_default() += 1;
            }
        }

        let mut found = Self::default();
        let mut per_document: HashMap<&str, Vec<(ByteSpan, CanonicalId)>> = HashMap::new();
        for (sym, id) in index.symbols.iter().zip(identities) {
            let Some(id) = id else { continue };
            let takes_range = sym.class == SymbolClass::InWorkspace
                && matches!(sym.kind, SymbolKind::Function | SymbolKind::Method | SymbolKind::Type);
            let Some((document, name, range)) = enclosing_of(id).filter(|_| takes_range) else {
                continue;
            };
            let Some(doc) = prepared.get(document) else { continue };
            if doc.declaration_at(name).is_some() || !range.contains(&name) || sharing[&(document.as_str(), range)] > 1
            {
                continue;
            }
            let span = ByteSpan {
                start: doc.tree.skip_leading_comments(range),
                end: range.end,
            };
            if span.contains(&name) {
                found.spans.insert(id.clone(), (document.clone(), span));
                per_document.entry(document).or_default().push((span, id.clone()));
            }
        }
        for (document, spans) in per_document {
            found
                .by_document
                .insert(document.to_string(), DocumentSpans::new(spans));
        }
        found
    }

    /// Whether `id`'s definition span was taken from the backend.
    pub(super) fn contains(&self, id: &CanonicalId) -> bool {
        self.spans.contains_key(id)
    }

    /// The document and span taken from the backend for `id`, if any.
    pub(super) fn span_of(&self, id: &CanonicalId) -> Option<&(String, ByteSpan)> {
        self.spans.get(id)
    }

    /// The symbol whose supplied span is the narrowest one in `document` containing `offset`.
    pub(super) fn narrowest_at(&self, document: &str, offset: usize) -> Option<&CanonicalId> {
        self.by_document.get(document)?.narrowest_at(offset)
    }
}

impl DocumentSpans {
    fn new(mut spans: Vec<(ByteSpan, CanonicalId)>) -> Self {
        spans.sort_by_key(|(span, _)| (span.start, std::cmp::Reverse(span.end)));
        let mut ordered: Vec<(ByteSpan, CanonicalId, Option<usize>)> = Vec::with_capacity(spans.len());
        // The positions of the spans still open at the current start, outermost first.
        let mut open: Vec<usize> = Vec::new();
        for (span, id) in spans {
            while open.last().is_some_and(|&at| ordered[at].0.end <= span.start) {
                open.pop();
            }
            ordered.push((span, id, open.last().copied()));
            open.push(ordered.len() - 1);
        }
        Self { ordered }
    }

    fn narrowest_at(&self, offset: usize) -> Option<&CanonicalId> {
        let last_started = self.ordered.partition_point(|(span, _, _)| {
            #[cfg(test)]
            super::count_attribution_comparison();
            span.start <= offset
        });
        let mut at = last_started.checked_sub(1);
        while let Some(position) = at {
            #[cfg(test)]
            super::count_attribution_comparison();
            let (span, id, outer) = &self.ordered[position];
            if offset < span.end {
                return Some(id);
            }
            at = *outer;
        }
        None
    }
}

/// Each document's backend-supplied enclosing ranges as byte spans, keyed by the byte span of the
/// definition occurrence they enclose.
fn enclosing_byte_ranges(
    index: &ExtractedIndex,
    prepared: &PreparedCorpus,
) -> HashMap<String, HashMap<ByteSpan, ByteSpan>> {
    let mut out = HashMap::new();
    for (document, ranges) in &index.definition_enclosing_ranges {
        let (Some(doc), Some(encoding)) = (prepared.get(document), index.encoding_for(document)) else {
            continue;
        };
        let source = doc.tree.source();
        let spans = ranges
            .iter()
            .filter_map(|(occurrence, enclosing)| {
                let occurrence = range_to_span(source, &doc.line_index, *occurrence, encoding)?;
                let enclosing = range_to_span(source, &doc.line_index, *enclosing, encoding)?;
                Some((occurrence, enclosing))
            })
            .collect();
        out.insert(document.clone(), spans);
    }
    out
}
