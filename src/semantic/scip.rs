//! Language-neutral SCIP-protobuf translation: parsing SCIP symbol strings and ranges, and
//! translating a full SCIP index into the engine-neutral model.
//!
//! This module is pure and adapter-agnostic — any backend that produces a SCIP index (Rust via
//! `rust-analyzer`, Python via `scip-python`) translates through the same code, so the translation's
//! bug-fix surface is not duplicated per language.

use std::collections::BTreeMap;

use scip::symbol::parse_symbol;
use scip::types as scip_types;

use super::SemanticError;
use super::model::{
    AnalyzerProvenance, ExtractedIndex, ExtractedOccurrence, ExtractedSymbol, OccurrenceRole, PositionEncoding,
    SourceDocument, SourceRange, SymbolClass, SymbolKind, UnreadableOccurrence,
};
use crate::identity::{Descriptor, DescriptorSegment, SegmentKind};

/// Translate a SCIP position encoding into the model's.
fn translate_encoding(enc: scip_types::PositionEncoding) -> PositionEncoding {
    match enc {
        scip_types::PositionEncoding::UTF16CodeUnitOffsetFromLineStart => PositionEncoding::Utf16,
        scip_types::PositionEncoding::UTF32CodeUnitOffsetFromLineStart => PositionEncoding::Utf32,
        // rust-analyzer emits UTF-8 byte offsets; treat unspecified as UTF-8 to match its behavior.
        _ => PositionEncoding::Utf8,
    }
}

/// Translate a SCIP descriptor suffix into a segment kind.
pub(super) fn translate_suffix(suffix: scip_types::descriptor::Suffix) -> SegmentKind {
    use scip_types::descriptor::Suffix;
    match suffix {
        Suffix::Namespace | Suffix::Package => SegmentKind::Module,
        Suffix::Type => SegmentKind::Type,
        Suffix::Term => SegmentKind::Term,
        Suffix::Method => SegmentKind::Method,
        Suffix::TypeParameter => SegmentKind::TypeParameter,
        Suffix::Macro => SegmentKind::Macro,
        Suffix::Parameter | Suffix::Meta | Suffix::Local | Suffix::UnspecifiedSuffix => SegmentKind::Meta,
    }
}

/// A parsed SCIP symbol string, classified.
pub struct ParsedSymbol {
    /// The resolved descriptor, or `None` for a file-local symbol.
    pub descriptor: Option<Descriptor>,
}

/// Parse a SCIP symbol string into a descriptor, or `None` if it is a file-local symbol.
///
/// Local symbols (`local <id>`) have no global descriptor and are outside the identity projection's
/// domain. A global symbol's descriptor is `<package>` plus its ordered descriptor segments.
pub fn parse_scip_symbol(symbol: &str) -> ParsedSymbol {
    if scip::symbol::is_local_symbol(symbol) {
        return ParsedSymbol { descriptor: None };
    }
    match parse_symbol(symbol) {
        Ok(sym) => {
            let package = sym.package.name.clone();
            let segments: Vec<DescriptorSegment> = sym
                .descriptors
                .iter()
                .map(|d| {
                    let kind = translate_suffix(d.suffix.enum_value_or(scip_types::descriptor::Suffix::Meta));
                    DescriptorSegment::new(d.name.clone(), kind)
                })
                .collect();
            if segments.is_empty() {
                ParsedSymbol { descriptor: None }
            } else {
                ParsedSymbol {
                    descriptor: Some(Descriptor::new(package, segments)),
                }
            }
        }
        // An unparsable symbol string is treated as having no global descriptor.
        Err(_) => ParsedSymbol { descriptor: None },
    }
}

/// Read a legacy SCIP range (`[startLine, startChar, endChar]` or
/// `[startLine, startChar, endLine, endChar]`) into a [`SourceRange`].
/// A range with a negative coordinate is unreadable.
pub(super) fn read_legacy_range(range: &[i32]) -> Option<SourceRange> {
    match range {
        [sl, sc, ec] => source_range(*sl, *sc, *sl, *ec),
        [sl, sc, el, ec] => source_range(*sl, *sc, *el, *ec),
        _ => None,
    }
}

/// Build a [`SourceRange`] from SCIP's signed coordinates, or `None` when any is negative.
fn source_range(start_line: i32, start_char: i32, end_line: i32, end_char: i32) -> Option<SourceRange> {
    Some(SourceRange::new(
        u32::try_from(start_line).ok()?,
        u32::try_from(start_char).ok()?,
        u32::try_from(end_line).ok()?,
        u32::try_from(end_char).ok()?,
    ))
}

fn single_line(range: &scip_types::SingleLineRange) -> Option<SourceRange> {
    source_range(range.line, range.start_character, range.line, range.end_character)
}

fn multi_line(range: &scip_types::MultiLineRange) -> Option<SourceRange> {
    source_range(
        range.start_line,
        range.start_character,
        range.end_line,
        range.end_character,
    )
}

/// The position a typed occurrence range names, or `None` for an absent, unrecognized, or negative-coordinate variant.
pub(super) fn typed_range_position(typed: &Option<scip_types::occurrence::Typed_range>) -> Option<SourceRange> {
    use scip_types::occurrence::Typed_range;
    match typed {
        Some(Typed_range::SingleLineRange(range)) => single_line(range),
        Some(Typed_range::MultiLineRange(range)) => multi_line(range),
        _ => None,
    }
}

/// The position a typed enclosing range names, or `None` for an absent, unrecognized, or negative-coordinate variant.
fn typed_enclosing_position(typed: &Option<scip_types::occurrence::Typed_enclosing_range>) -> Option<SourceRange> {
    use scip_types::occurrence::Typed_enclosing_range;
    match typed {
        Some(Typed_enclosing_range::SingleLineEnclosingRange(range)) => single_line(range),
        Some(Typed_enclosing_range::MultiLineEnclosingRange(range)) => multi_line(range),
        _ => None,
    }
}

/// Read a position from its typed form when that is a recognized variant, else from its legacy
/// slice when that is well formed, else `None`.
fn read_position(typed: Option<SourceRange>, legacy: &[i32]) -> Option<SourceRange> {
    typed.or_else(|| read_legacy_range(legacy))
}

/// The bit corresponding to SCIP's `SymbolRole::Definition` in an occurrence's `symbol_roles` bitset.
pub(super) const DEFINITION_ROLE_BIT: i32 = 1;

/// Map a symbol kind from the SCIP terminal descriptor suffix.
///
/// SCIP gives every callable the method suffix, so a callable is a method only when it hangs off a
/// type (`Type#m()`, or rust-analyzer's `impl#[Type]m()`); any other parent — a module, or an
/// enclosing function for a nested one — makes it a function.
pub(super) fn symbol_kind_from(descriptor: &Descriptor) -> SymbolKind {
    match descriptor.segments.last().map(|s| s.kind) {
        Some(SegmentKind::Module) => SymbolKind::Module,
        Some(SegmentKind::Type) => SymbolKind::Type,
        Some(SegmentKind::Method) => {
            let parent = descriptor.segments.iter().rev().nth(1).map(|s| s.kind);
            match parent {
                Some(SegmentKind::Type | SegmentKind::TypeParameter) => SymbolKind::Method,
                _ => SymbolKind::Function,
            }
        }
        Some(SegmentKind::Term) => SymbolKind::Constant,
        _ => SymbolKind::Other,
    }
}

/// Translate a full SCIP index into the engine-neutral model.
///
/// Symbols with a definition occurrence in the index are classified in-workspace; symbols that only
/// appear as references (no definition) are classified external — a first-class reference target
/// with no definition span. Occurrences with no usable symbol identity (local symbols and symbol
/// strings that do not parse) have no global descriptor, so only their ranges are kept, per document.
///
/// An occurrence of a global symbol with no readable position is recorded in
/// `unreadable_occurrences`. An index with symbol occurrences none of which has a readable position
/// is refused with [`SemanticError::UnreadablePositions`].
pub fn translate_index(
    index: &scip_types::Index,
    provenance: &AnalyzerProvenance,
) -> Result<ExtractedIndex, SemanticError> {
    let mut documents = Vec::new();
    let mut local_occurrence_ranges: BTreeMap<String, Vec<SourceRange>> = BTreeMap::new();
    let mut definition_enclosing_ranges: BTreeMap<String, BTreeMap<SourceRange, SourceRange>> = BTreeMap::new();
    let mut unreadable_occurrences = Vec::new();
    let mut named_occurrences = 0usize;
    let mut readable_occurrences = 0usize;
    // Accumulate occurrences per SCIP symbol string, preserving whether a definition was seen.
    struct Acc {
        descriptor: Option<Descriptor>,
        occurrences: Vec<ExtractedOccurrence>,
        has_definition: bool,
    }
    // BTreeMap keeps symbol iteration order deterministic regardless of document/occurrence order.
    let mut by_symbol: BTreeMap<String, Acc> = BTreeMap::new();

    for doc in &index.documents {
        let encoding = translate_encoding(
            doc.position_encoding
                .enum_value_or(scip_types::PositionEncoding::UTF8CodeUnitOffsetFromLineStart),
        );
        documents.push(SourceDocument {
            path: doc.relative_path.clone(),
            encoding,
        });
        for occ in &doc.occurrences {
            // An occurrence with no symbol names nothing, such as one emitted only for highlighting,
            // so it neither persists nor counts as resolving a call.
            if occ.symbol.is_empty() {
                continue;
            }
            named_occurrences += 1;
            let parsed = parse_scip_symbol(&occ.symbol);
            let is_definition = occ.symbol_roles & DEFINITION_ROLE_BIT != 0;
            let role = if is_definition {
                OccurrenceRole::Definition
            } else {
                OccurrenceRole::Reference
            };
            let Some(range) = read_position(typed_range_position(&occ.typed_range), &occ.range) else {
                if let Some(descriptor) = parsed.descriptor {
                    unreadable_occurrences.push(UnreadableOccurrence {
                        document_path: doc.relative_path.clone(),
                        descriptor,
                        role,
                    });
                }
                continue;
            };
            readable_occurrences += 1;
            if parsed.descriptor.is_none() {
                local_occurrence_ranges
                    .entry(doc.relative_path.clone())
                    .or_default()
                    .push(range);
                continue;
            }
            if is_definition
                && let Some(enclosing) = read_position(
                    typed_enclosing_position(&occ.typed_enclosing_range),
                    &occ.enclosing_range,
                )
            {
                definition_enclosing_ranges
                    .entry(doc.relative_path.clone())
                    .or_default()
                    .entry(range)
                    .or_insert(enclosing);
            }
            let entry = by_symbol.entry(occ.symbol.clone()).or_insert_with(|| Acc {
                descriptor: parsed.descriptor.clone(),
                occurrences: Vec::new(),
                has_definition: false,
            });
            entry.has_definition |= is_definition;
            entry.occurrences.push(ExtractedOccurrence {
                document_path: doc.relative_path.clone(),
                range,
                role,
            });
        }
    }

    if named_occurrences > 0 && readable_occurrences == 0 {
        return Err(SemanticError::UnreadablePositions {
            analyzer_name: provenance.analyzer_name.clone(),
            analyzer_version: provenance.analyzer_version.clone(),
        });
    }

    let symbols = by_symbol
        .into_values()
        .filter_map(|acc| {
            let descriptor = acc.descriptor?;
            let kind = symbol_kind_from(&descriptor);
            let class = if acc.has_definition {
                SymbolClass::InWorkspace
            } else {
                SymbolClass::External
            };
            Some(ExtractedSymbol {
                descriptor: Some(descriptor),
                kind,
                class,
                occurrences: acc.occurrences,
            })
        })
        .collect();

    Ok(ExtractedIndex {
        provenance: provenance.clone(),
        documents,
        symbols,
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges,
        definition_enclosing_ranges,
        unreadable_occurrences,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_scip_symbol_has_no_descriptor() {
        let parsed = parse_scip_symbol("local 42");
        assert!(parsed.descriptor.is_none());
    }

    #[test]
    fn global_scip_symbol_projects_descriptor_with_terminal_name() {
        // A rust-analyzer SCIP symbol for a method `connect` on `Client` in module `net`.
        let sym = "rust-analyzer cargo mycrate 0.1.0 net/Client#connect().";
        let parsed = parse_scip_symbol(sym);
        let descriptor = parsed.descriptor.expect("global symbol has a descriptor");
        assert_eq!(descriptor.terminal_name(), Some("connect"));
    }

    #[test]
    fn callable_kind_follows_its_enclosing_segment() {
        // Free function, inherent method, trait method, trait-impl method (`impl#[Type]`), nested function.
        for (symbol, expected) in [
            ("rust-analyzer cargo c 0.1.0 net/open().", SymbolKind::Function),
            ("rust-analyzer cargo c 0.1.0 net/Client#connect().", SymbolKind::Method),
            ("rust-analyzer cargo c 0.1.0 net/Conn#close().", SymbolKind::Method),
            (
                "rust-analyzer cargo c 0.1.0 net/impl#[`Client`]fmt().",
                SymbolKind::Method,
            ),
            ("scip-python python p 0 `pkg.mod`/build().", SymbolKind::Function),
            ("scip-python python p 0 `pkg.mod`/Widget#size().", SymbolKind::Method),
            (
                "scip-python python p 0 `pkg.mod`/build().inner().",
                SymbolKind::Function,
            ),
        ] {
            let descriptor = parse_scip_symbol(symbol).descriptor.unwrap();
            assert_eq!(symbol_kind_from(&descriptor), expected, "{symbol}");
        }
    }

    #[test]
    fn translate_index_classifies_definitions_and_external_references() {
        use scip::types::{Document, Index, Occurrence, PositionEncoding};

        // A document with a definition of `f` and a reference to an undefined `g` (external).
        let mut def = Occurrence::new();
        def.symbol = "rust-analyzer cargo mycrate 0.1.0 f().".to_string();
        def.range = vec![0, 3, 4];
        // The protocol's own definition role, not the constant under test.
        def.symbol_roles = scip::types::SymbolRole::Definition as i32;

        let mut ext = Occurrence::new();
        ext.symbol = "rust-analyzer cargo other 0.1.0 g().".to_string();
        ext.range = vec![0, 9, 10];
        ext.symbol_roles = 0;

        let mut doc = Document::new();
        doc.relative_path = "m.rs".to_string();
        doc.position_encoding = PositionEncoding::UTF8CodeUnitOffsetFromLineStart.into();
        doc.occurrences = vec![def, ext];

        let mut index = Index::new();
        index.documents = vec![doc];

        let provenance = AnalyzerProvenance {
            analyzer_name: "rust-analyzer".to_string(),
            analyzer_version: "test".to_string(),
        };
        let translated = translate_index(&index, &provenance).unwrap();

        let f = translated
            .symbols
            .iter()
            .find(|s| s.terminal_name() == Some("f"))
            .unwrap();
        assert_eq!(f.class, SymbolClass::InWorkspace, "a defined symbol is in-workspace");
        assert_eq!(f.occurrences[0].role, OccurrenceRole::Definition);
        let g = translated
            .symbols
            .iter()
            .find(|s| s.terminal_name() == Some("g"))
            .unwrap();
        assert_eq!(g.class, SymbolClass::External, "a referenced-only symbol is external");
        // The document's declared encoding is carried through as UTF-8.
        assert_eq!(
            translated.encoding_for("m.rs"),
            Some(crate::semantic::model::PositionEncoding::Utf8)
        );
    }

    // Each declared position encoding maps a range on a line with a multi-unit character to the same
    // byte span: the range `bc` after `a😀` starts at a different character offset per encoding.
    #[test]
    fn each_position_encoding_maps_ranges_on_non_ascii_lines_to_the_same_bytes() {
        use crate::graph::range::{ByteSpan, LineIndex, range_to_span};
        use scip::types::{Document, Index, Occurrence, PositionEncoding as Declared};

        let source = "a\u{1F600}bc\n";
        let cases = [
            ("utf8.py", Declared::UTF8CodeUnitOffsetFromLineStart, [5, 7]),
            ("utf16.py", Declared::UTF16CodeUnitOffsetFromLineStart, [3, 5]),
            ("utf32.py", Declared::UTF32CodeUnitOffsetFromLineStart, [2, 4]),
        ];
        let mut index = Index::new();
        for (path, encoding, [start, end]) in cases {
            let mut occ = Occurrence::new();
            occ.symbol = "scip-python python p 0 f().".to_string();
            occ.range = vec![0, start, end];
            let mut doc = Document::new();
            doc.relative_path = path.to_string();
            doc.position_encoding = encoding.into();
            doc.occurrences = vec![occ];
            index.documents.push(doc);
        }
        let provenance = AnalyzerProvenance {
            analyzer_name: "scip-python".to_string(),
            analyzer_version: "test".to_string(),
        };
        let translated = translate_index(&index, &provenance).unwrap();

        let lines = LineIndex::new(source);
        assert_eq!(translated.symbols.len(), 1);
        for (path, _, _) in cases {
            let occurrence = translated.symbols[0]
                .occurrences
                .iter()
                .find(|o| o.document_path == path)
                .unwrap();
            let encoding = translated.encoding_for(path).unwrap();
            assert_eq!(
                range_to_span(source, &lines, occurrence.range, encoding),
                Some(ByteSpan { start: 5, end: 7 }),
                "{path}"
            );
        }
    }

    #[test]
    fn occurrences_without_a_usable_symbol_keep_only_their_range() {
        use scip::types::{Document, Index, Occurrence};

        let occurrence = |symbol: &str, range: Vec<i32>| {
            let mut occ = Occurrence::new();
            occ.symbol = symbol.to_string();
            occ.range = range;
            occ
        };
        let mut doc = Document::new();
        doc.relative_path = "m.py".to_string();
        doc.occurrences = vec![
            occurrence("local 7", vec![0, 0, 1]),
            occurrence("not a scip symbol", vec![1, 0, 1]),
            occurrence("scip-python python p 0 f().", vec![2, 0, 1]),
            occurrence("", vec![3, 0, 1]),
        ];
        let mut index = Index::new();
        index.documents = vec![doc];

        let provenance = AnalyzerProvenance {
            analyzer_name: "scip-python".to_string(),
            analyzer_version: "test".to_string(),
        };
        let translated = translate_index(&index, &provenance).unwrap();

        assert_eq!(
            translated.local_occurrence_ranges["m.py"],
            [SourceRange::new(0, 0, 0, 1), SourceRange::new(1, 0, 1, 1)]
        );
        assert_eq!(translated.symbols.len(), 1, "only the parsable symbol is persisted");
    }

    fn one_occurrence_index(occurrence: scip_types::Occurrence) -> scip_types::Index {
        let mut doc = scip_types::Document::new();
        doc.relative_path = "m.py".to_string();
        doc.occurrences = vec![occurrence];
        let mut index = scip_types::Index::new();
        index.documents = vec![doc];
        index
    }

    fn test_provenance() -> AnalyzerProvenance {
        AnalyzerProvenance {
            analyzer_name: "scip-python".to_string(),
            analyzer_version: "test".to_string(),
        }
    }

    #[test]
    fn a_multi_line_typed_position_is_read() {
        let mut occ = scip_types::Occurrence::new();
        occ.symbol = "scip-python python p 0 f().".to_string();
        let mut range = scip_types::MultiLineRange::new();
        range.start_line = 2;
        range.start_character = 4;
        range.end_line = 5;
        range.end_character = 1;
        occ.set_multi_line_range(range);

        let translated = translate_index(&one_occurrence_index(occ), &test_provenance()).unwrap();

        assert_eq!(translated.symbols[0].occurrences[0].range, SourceRange::new(2, 4, 5, 1));
    }

    #[test]
    fn an_unrecognized_typed_encoding_falls_back_to_the_legacy_encoding() {
        use protobuf::Message;

        let mut occ = scip_types::Occurrence::new();
        occ.symbol = "scip-python python p 0 f().".to_string();
        occ.range = vec![0, 3, 4];
        // A typed variant this release does not know arrives as an unknown field.
        occ.special_fields
            .mut_unknown_fields()
            .add_length_delimited(99, vec![8, 1]);
        let bytes = one_occurrence_index(occ).write_to_bytes().unwrap();
        let index = scip_types::Index::parse_from_bytes(&bytes).unwrap();

        let translated = translate_index(&index, &test_provenance()).unwrap();

        assert_eq!(translated.symbols[0].occurrences[0].range, SourceRange::new(0, 3, 0, 4));
    }

    #[test]
    fn a_recognized_typed_position_wins_over_a_well_formed_legacy_position() {
        let mut occ = scip_types::Occurrence::new();
        occ.symbol = "scip-python python p 0 f().".to_string();
        occ.range = vec![7, 1, 9];
        let mut range = scip_types::SingleLineRange::new();
        range.line = 2;
        range.start_character = 4;
        range.end_character = 6;
        occ.set_single_line_range(range);

        let translated = translate_index(&one_occurrence_index(occ), &test_provenance()).unwrap();

        assert_eq!(translated.symbols[0].occurrences[0].range, SourceRange::new(2, 4, 2, 6));
    }

    #[test]
    fn a_position_with_a_negative_coordinate_is_unreadable() {
        let occurrence = |symbol: &str, range: Vec<i32>| {
            let mut occ = scip_types::Occurrence::new();
            occ.symbol = symbol.to_string();
            occ.range = range;
            occ
        };
        let mut doc = scip_types::Document::new();
        doc.relative_path = "m.py".to_string();
        doc.occurrences = vec![
            occurrence("scip-python python p 0 f().", vec![0, 0, 1]),
            occurrence("scip-python python p 0 g().", vec![-1, 0, 1]),
        ];
        let mut index = scip_types::Index::new();
        index.documents = vec![doc];

        let translated = translate_index(&index, &test_provenance()).unwrap();

        assert_eq!(translated.symbols.len(), 1);
        assert_eq!(translated.unreadable_occurrences.len(), 1);
    }

    #[test]
    fn a_typed_position_with_a_negative_coordinate_falls_back_to_the_legacy_encoding() {
        let mut occ = scip_types::Occurrence::new();
        occ.symbol = "scip-python python p 0 f().".to_string();
        occ.range = vec![0, 3, 4];
        let mut range = scip_types::SingleLineRange::new();
        range.line = 0;
        range.start_character = -3;
        range.end_character = 4;
        occ.set_single_line_range(range);

        let translated = translate_index(&one_occurrence_index(occ), &test_provenance()).unwrap();

        assert_eq!(translated.symbols[0].occurrences[0].range, SourceRange::new(0, 3, 0, 4));
    }

    #[test]
    fn an_index_whose_every_position_has_a_negative_coordinate_is_refused() {
        let mut occ = scip_types::Occurrence::new();
        occ.symbol = "scip-python python p 0 f().".to_string();
        occ.range = vec![0, -3, 4, -1];

        let error = translate_index(&one_occurrence_index(occ), &test_provenance()).unwrap_err();

        assert!(matches!(error, SemanticError::UnreadablePositions { .. }), "{error:?}");
    }
}
