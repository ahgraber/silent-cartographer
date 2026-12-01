//! The diff-seeded impact assessment: `impact` takes a parsed patch plus the pre-change content of
//! each touched file, resolves each changed pre-change byte range to the declarations it touched,
//! unions those seeds' `dependents`, and grades the answer against the change's pre-change side — so
//! a diff-seeded answer is never presented as exact when the index no longer matches the change being
//! asked about.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::git::SeedMode;
use crate::graph::range::{ByteSpan, PositionIndex};
use crate::graph::store::{DEPENDENTS_HORIZON, SymbolRow};
use crate::graph::syntax::{Language, MemberKind, SyntaxDeclaration, SyntaxTree};
use crate::identity::CanonicalId;

use super::diff::{FileChange, LineIndex, LineRange};
use super::output::{Answer, LineColumns, Location, SymbolView};
use super::{DependentsReport, OrderMode, QueryEngine, QueryError};

/// Whether the index the answer was drawn from matches the change's pre-change state, and — when it
/// does not — the recovery procedure that obligation carries.
///
/// The label and the recipe are one value because they are one decision:
/// `.specs/specs/code-navigation/spec.md:489` requires every approximate answer to carry a runnable
/// recovery procedure, and an exact answer has none to carry. Held as two fields, either could
/// appear without the other.
///
/// Flattened into the report, so `exactness` and `recovery` remain sibling keys.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "exactness", rename_all = "snake_case")]
pub enum Exactness {
    /// The index's recorded content hash matches the change's pre-change side exactly, and that
    /// pre-change side is one this workspace can actually reconstruct — a hash match produced by a
    /// lossy substitution does not count.
    Exact,
    /// The index was built from a source state that differs from the change's pre-change side, or
    /// that pre-change side could not be reconstructed from this workspace in the first place, so
    /// the impact answer may not reflect the change actually being asked about.
    Approximate {
        /// The runnable procedure that produces an exact answer.
        recovery: RecoveryRecipe,
    },
}

impl Exactness {
    /// Whether the answer is approximate — the label alone, for a caller that needs the grade
    /// without the recipe.
    pub fn is_approximate(&self) -> bool {
        matches!(self, Exactness::Approximate { .. })
    }
}

/// Whether the change's regions resolved to indexed declarations, and — when they did not — which
/// kind of nothing that is.
///
/// The two empty cases mean different things to a caller and must not collapse into one: "your
/// change touches nothing the graph tracks" is a definite none, while "no region resolved and at
/// least one sat in a document this index never saw" is a resolution gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SeedOutcome {
    /// At least one changed region resolved to an indexed declaration.
    Seeded,
    /// Every changed region sat inside a document the index holds, but none overlapped a
    /// declaration narrower than the file itself — a definite none.
    NoIndexedSymbolTouched,
    /// No region resolved to a seed, and at least one sat in a document the index never saw at
    /// all — a resolution gap, not a definite none.
    NoneResolvable,
}

/// One seed declaration a changed region resolved to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SeedView {
    /// The seed's identity and name.
    pub symbol: SymbolView,
    /// The seed's own definition location, absent for an external symbol with no source here.
    pub location: Option<Location>,
}

/// A changed pre-change region in a document the index does not hold, disclosed rather than dropped.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UnmappableRegion {
    /// The document the region sits in.
    pub document_path: String,
    /// The region's start byte offset on the pre-change side.
    pub span_start: usize,
    /// The region's end byte offset on the pre-change side.
    pub span_end: usize,
    /// The region as line and column in the pre-change text; absent when that text was unreadable.
    #[serde(flatten)]
    pub line_column: LineColumns,
}

/// The runnable recovery procedure an approximate answer carries: the shell steps that produce an
/// exact answer, with the resolved base revision, index path, and workspace identity already
/// substituted.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RecoveryRecipe {
    /// The pre-change revision the recipe rebuilds a worktree at.
    pub base_revision: String,
    /// The throwaway index path the recipe builds and re-queries against — never the index this
    /// answer was drawn from, so following the recipe cannot replace the caller's live index with a
    /// historical one.
    pub db: String,
    /// The workspace identity the rebuilt index must be pinned to.
    pub workspace: String,
    /// The steps, in order, as shell command lines. A line beginning with `#` is guidance and a
    /// shell no-op, so the whole block stays copy-pasteable.
    pub steps: Vec<String>,
}

/// A diff-seeded impact answer: which change seeded it, what that change touched, how far the reach
/// extends, and whether the index it was drawn from actually matches the change.
///
/// An impact answer is always `Outcome::Found` carrying exactly one report, including when the
/// change touched no indexed declaration: the definite-none is carried by `seed_outcome` plus an
/// empty `seeds`/`dependents`, because the freshness requirement obliges *every* impact answer to
/// carry its exact/approximate label, and a payload-free `Outcome::Empty` has nowhere to put it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ImpactReport {
    /// The seed mode label (`working_tree`, `staged`, or `range`).
    pub seed_mode: &'static str,
    /// The resolved pre-change revision the diff was taken against.
    pub base_revision: String,
    /// Whether the index matches the change's pre-change state, with the recovery procedure an
    /// approximate answer carries.
    #[serde(flatten)]
    pub exactness: Exactness,
    /// Whether the change's regions resolved to indexed declarations.
    pub seed_outcome: SeedOutcome,
    /// The seed declarations the change's regions resolved to, ordered by canonical identity.
    pub seeds: Vec<SeedView>,
    /// The changed regions that sat in a document the index does not hold, present only when any
    /// such region was produced.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unmappable: Vec<UnmappableRegion>,
    /// The snapshot the reported dependents were drawn from. Always the current index: there is one
    /// index, so a range-seeded answer's seeds resolve against the range's pre-change side while its
    /// dependents are whatever the index holds now — a distinction a caller reading a range answer
    /// would otherwise have to infer.
    pub dependents_snapshot: &'static str,
    /// The union of the seeds' `dependents` reach.
    pub dependents: DependentsReport,
}

/// Everything an impact assessment needs from outside the query layer, gathered by the command
/// handler so this module performs no discovery, no subprocess, and no filesystem access of its own.
pub struct ImpactRequest<'a> {
    /// The seed mode the caller chose, for the answer's mode label and the recovery re-run line.
    pub mode: &'a SeedMode,
    /// The path narrowing the caller applied, for the recovery re-run line.
    pub paths: &'a [PathBuf],
    /// The pre-change revision the boundary resolved for that mode.
    pub base_revision: &'a str,
    /// The patch's per-file entries, already parsed onto the pre-change side.
    pub changes: &'a [FileChange],
    /// The pre-change content of each touched file, keyed by its pre-change path — the text the
    /// pre-change byte offsets index into.
    pub pre_contents: &'a BTreeMap<String, String>,
    /// The post-change content of each touched file with an insertion-only range, keyed by its
    /// post-change path. A file that could not be read has no entry.
    pub post_contents: &'a BTreeMap<String, String>,
    /// The language the post-change content is parsed as.
    pub language: Language,
    /// The content hash of the workspace's discovered sources with this change reverted: the
    /// change's pre-change side as `build` would have seen it.
    pub pre_change_hash: &'a str,
    /// The content hash the index recorded at build time.
    pub index_hash: &'a str,
    /// The index path and workspace identity a recovery recipe must name.
    pub db: &'a str,
    /// The workspace identity a recovery recipe must name.
    pub workspace: &'a str,
    /// The workspace root's path prefix within the repository (trailing `/` included when
    /// non-empty), so the recovery recipe rebuilds the workspace subtree — `<worktree>/<prefix>` —
    /// rather than the repository root.
    pub prefix: &'a str,
    /// Whether the change's pre-change side can actually be reconstructed from this workspace.
    ///
    /// A hash match alone does not certify exactness: the pre-change side is rebuilt by substituting
    /// each changed file's base content wholesale, and that substitution is lossy whenever a file
    /// carries edits the selected diff does not describe (a staged file with further unstaged edits,
    /// or a revision range whose head is not what is checked out) — the substitution can then land
    /// on a state the index happens to match by hash while still not describing the workspace.
    /// `Exactness::Exact` requires both `pre_change_hash == index_hash` and this.
    pub reconstructible: bool,
    /// The discovered sources git does not track — exactly "discovered but untracked" — that the
    /// recovery recipe's copy step must materialize into the throwaway worktree, since a bare `git
    /// worktree add` populates only tracked files.
    pub untracked_sources: &'a [String],
    /// The resolved head revision of a revision-range seed, so the recovery recipe can re-run its
    /// query from a worktree at the range's head — the only tree from which reverting the range's
    /// diff reconstructs the base. `None` for `WorkingTree`, `Staged`, and a bare single-revision
    /// spec, none of which name a range.
    pub range_head: Option<&'a str>,
    /// The depth bound the detailed dependents run to.
    pub depth: u32,
    /// The order selector for the detailed dependent rows.
    pub order: OrderMode,
}

impl QueryEngine<'_> {
    /// `impact`: the reverse-reachability impact of a change, seeded from its diff rather than from a
    /// symbol the caller names.
    pub fn impact(&self, request: &ImpactRequest<'_>) -> Result<Answer<ImpactReport>, QueryError> {
        let (provenance, freshness) = self.provenance_and_freshness()?;

        let (seeds, unmappable) = self.resolve_seeds(request)?;

        let seed_views: Vec<SeedView> = seeds
            .values()
            .map(|row| {
                Ok(SeedView {
                    symbol: super::symbol_view(row),
                    location: super::location_of(self.store, row)?,
                })
            })
            .collect::<Result<_, QueryError>>()?;

        let dependents = self.union_dependents(seeds.keys(), request.depth, request.order)?;

        let exactness = if request.pre_change_hash == request.index_hash && request.reconstructible {
            Exactness::Exact
        } else {
            Exactness::Approximate {
                recovery: recovery_recipe(request),
            }
        };

        let seed_outcome = if !seed_views.is_empty() {
            SeedOutcome::Seeded
        } else if !unmappable.is_empty() {
            SeedOutcome::NoneResolvable
        } else {
            SeedOutcome::NoIndexedSymbolTouched
        };

        let report = ImpactReport {
            seed_mode: mode_label(request.mode),
            base_revision: request.base_revision.to_string(),
            exactness,
            seed_outcome,
            seeds: seed_views,
            unmappable,
            dependents_snapshot: "current_index",
            dependents,
        };
        Ok(Answer::found(vec![report], provenance, freshness))
    }

    /// Resolve every changed pre-change region in `request` to the seed declarations it touched,
    /// applying the seed rule ([`removal_seeds`] for a range that removes or replaces lines,
    /// [`insertion_seeds`] for one that only inserts) to each region and deduplicating
    /// survivors by canonical identity across hunks and files.
    ///
    /// A region in a document the index does not hold, an insertion whose post-change content cannot
    /// be resolved, or a file whose pre-change content the boundary could not read, is disclosed as
    /// an [`UnmappableRegion`] rather than silently dropped.
    fn resolve_seeds(
        &self,
        request: &ImpactRequest<'_>,
    ) -> Result<(BTreeMap<CanonicalId, SymbolRow>, Vec<UnmappableRegion>), QueryError> {
        let mut seeds: BTreeMap<CanonicalId, SymbolRow> = BTreeMap::new();
        let mut unmappable: Vec<UnmappableRegion> = Vec::new();

        for change in request.changes {
            // A file the change added has no pre-change side, so it contributes nothing — a newly
            // added declaration has no pre-existing dependents.
            let Some(pre_path) = &change.pre_path else { continue };

            let Some(pre_text) = request.pre_contents.get(pre_path) else {
                // The boundary could not read this file's pre-change side at all: one disclosed
                // region for the whole file, since there is no content to derive per-range bounds
                // from.
                unmappable.push(UnmappableRegion {
                    document_path: pre_path.clone(),
                    span_start: 0,
                    span_end: 0,
                    line_column: LineColumns::default(),
                });
                continue;
            };

            let holds = self.store.holds_document(pre_path)?;
            // One `LineIndex` per file, reused across every hunk it carries.
            let line_index = LineIndex::new(pre_text);
            let positions = PositionIndex::new(pre_text);
            // Parsed at most once per file, and only when a seed field or variant needs its attributes.
            let mut rust_tree: Option<Option<SyntaxTree>> = None;
            // Parsed at most once per file, and only when the file has an insertion.
            let mut post_change: Option<Option<PostChange>> = None;

            for (index, range) in change.pre_ranges.iter().enumerate() {
                let (start, end) = line_index.byte_range(*range);
                // A range resolving to no symbol in a document the index does hold is a benign
                // no-declaration region — contributes nothing, and is not unmappable.
                let selected = if !holds {
                    None
                } else if range.count == 0 {
                    let post = post_change
                        .get_or_insert_with(|| PostChange::parse(request, change, &line_index))
                        .as_ref();
                    self.resolve_insertion(pre_path, pre_text, post, change.post_ranges.get(index))?
                } else {
                    let overlapping = self.store.symbols_overlapping_span(pre_path, start, end)?;
                    Some(removal_seeds(overlapping, (start, end), &mut |row| {
                        let tree = rust_tree.get_or_insert_with(|| SyntaxTree::parse(pre_text, Language::Rust));
                        let (span_start, span_end) = row.span?;
                        tree.as_ref()?.rust_member_form_start(ByteSpan {
                            start: span_start,
                            end: span_end,
                        })
                    }))
                };
                let Some(selected) = selected else {
                    unmappable.push(UnmappableRegion {
                        document_path: pre_path.clone(),
                        span_start: start,
                        span_end: end,
                        line_column: positions.span(start, end).into(),
                    });
                    continue;
                };
                for row in selected {
                    seeds.entry(row.canonical_id.clone()).or_insert(row);
                }
            }
        }

        unmappable.sort_by(|a, b| {
            a.document_path
                .cmp(&b.document_path)
                .then_with(|| a.span_start.cmp(&b.span_start))
                .then_with(|| a.span_end.cmp(&b.span_end))
        });
        Ok((seeds, unmappable))
    }

    /// The seeds of a range that only inserts lines, resolved through the file's post-change text;
    /// `None` when that cannot be done — the text was not read, the hunk's post-change range is
    /// missing, or the text does not parse where the lines were inserted.
    fn resolve_insertion(
        &self,
        pre_path: &str,
        pre_text: &str,
        post: Option<&PostChange>,
        hunk: Option<&LineRange>,
    ) -> Result<Option<Vec<SymbolRow>>, QueryError> {
        let (Some(post), Some(hunk)) = (post, hunk) else {
            return Ok(None);
        };
        match post.locate(*hunk, pre_text) {
            Located::Unmappable => Ok(None),
            Located::Undeclared { point } => match self.stored_part_around(pre_path, point)? {
                Some(stored) => self.insertion_seeds_in(pre_path, stored, false),
                None => Ok(Some(Vec::new())),
            },
            Located::Part {
                part,
                in_attributes,
                point,
            } => match self.stored_part_around(pre_path, point)? {
                Some(stored) if stored.1 - stored.0 < part.1 - part.0 => {
                    self.insertion_seeds_in(pre_path, stored, false)
                }
                _ => self.insertion_seeds_in(pre_path, part, in_attributes),
            },
        }
    }

    /// The seeds of an insertion whose innermost containing declaration occupies `part` before the change.
    fn insertion_seeds_in(
        &self,
        pre_path: &str,
        part: (usize, usize),
        in_attributes: bool,
    ) -> Result<Option<Vec<SymbolRow>>, QueryError> {
        let overlapping = self.store.symbols_overlapping_span(pre_path, part.0, part.1)?;
        Ok(Some(insertion_seeds(overlapping, part, in_attributes)))
    }

    /// The span of the narrowest stored declaration that strictly contains the pre-change `point`.
    /// The indexer supplies spans the syntax tree cannot see, such as a function a macro generates.
    fn stored_part_around(&self, pre_path: &str, point: usize) -> Result<Option<(usize, usize)>, QueryError> {
        let rows = self.store.symbols_overlapping_span(pre_path, point, point + 1)?;
        Ok(drop_document_module(rows)
            .iter()
            .map(span_of)
            .filter(|(start, end)| *start < point && point < *end)
            .min_by_key(|(start, end)| end - start))
    }

    /// The union of `dependents` reached from every seed: one combined walk over the whole seed set
    /// (see [`GraphStore::dependents_of_seeds`](crate::graph::store::GraphStore::dependents_of_seeds)),
    /// so each dependent arrives exactly once at its shortest distance from any seed, under the same
    /// order selector a single-seed answer applies — then split at `depth`
    /// exactly as [`QueryEngine::dependents`] splits a single-seed walk.
    fn union_dependents<'a>(
        &self,
        seed_ids: impl Iterator<Item = &'a CanonicalId>,
        depth: u32,
        order: OrderMode,
    ) -> Result<DependentsReport, QueryError> {
        let seeds: Vec<CanonicalId> = seed_ids.cloned().collect();
        let mut rows = self.store.dependents_of_seeds(&seeds, DEPENDENTS_HORIZON)?;
        self.order_dependent_rows(&mut rows, order)?;

        // No detail level: a multi-seed walk answers with location-only rows.
        self.dependents_report(&rows, depth, None, None)
    }
}

/// Keep only the candidates minimal under span containment: drop any candidate whose span strictly
/// contains another candidate's span (`a.start <= b.start && b.end <= a.end && (a.start, a.end) !=
/// (b.start, b.end)`). Equal spans — same-descriptor twins — never eliminate each other, so both
/// survive.
///
/// Definition spans nest, so plain overlap would attach every edit in a file to every declaration
/// enclosing it; keeping only the minimal spans attaches a hunk to the narrowest declaration it
/// actually falls inside — a hunk inside a method seeds the method, not its enclosing type.
fn minimal_under_containment(rows: Vec<SymbolRow>) -> Vec<SymbolRow> {
    let spans: Vec<(usize, usize)> = rows
        .iter()
        .map(|r| r.span.expect("query selects span_start IS NOT NULL"))
        .collect();
    let mut keep = vec![true; rows.len()];
    for i in 0..rows.len() {
        for j in 0..rows.len() {
            if i == j {
                continue;
            }
            let (a_start, a_end) = spans[i];
            let (b_start, b_end) = spans[j];
            if a_start <= b_start && b_end <= a_end && (a_start, a_end) != (b_start, b_end) {
                keep[i] = false;
                break;
            }
        }
    }
    rows.into_iter()
        .zip(keep)
        .filter_map(|(row, k)| k.then_some(row))
        .collect()
}

/// Drop a document's own module — a row with a definition span and no header end — which encloses
/// every declaration in the file and would otherwise attach every edit to it.
fn drop_document_module(rows: Vec<SymbolRow>) -> Vec<SymbolRow> {
    rows.into_iter().filter(|r| r.header_end.is_some()).collect()
}

/// The post-change text of one file with an insertion, parsed once: where each pre-change range
/// went, and the declarations the post-change syntax holds.
struct PostChange {
    tree: SyntaxTree,
    declarations: Vec<SyntaxDeclaration>,
    line_index: LineIndex,
    hunks: HunkMap,
}

/// Where an insertion's lines landed relative to the pre-change declarations.
#[derive(Debug, PartialEq, Eq)]
enum Located {
    /// The post-change syntax does not parse where the lines were inserted.
    Unmappable,
    /// The post-change syntax holds no declaration present before the change that contains the
    /// inserted lines, or the lines are all blank; they sit at pre-change offset `point`.
    Undeclared { point: usize },
    /// The pre-change bytes of the innermost declaration that contains the inserted lines, whether the
    /// lines are attributes of a Rust field or variant, and the pre-change offset `point` they sit at.
    Part {
        part: (usize, usize),
        in_attributes: bool,
        point: usize,
    },
}

impl PostChange {
    /// Parse `change`'s post-change content; `None` when it was not read or does not parse at all.
    fn parse(request: &ImpactRequest<'_>, change: &FileChange, pre_index: &LineIndex) -> Option<Self> {
        let text = request.post_contents.get(change.post_path.as_ref()?)?;
        let tree = SyntaxTree::parse(text, request.language)?;
        let line_index = LineIndex::new(text);
        let hunks = HunkMap::new(change, pre_index, &line_index);
        let declarations = tree.all_declarations();
        Some(Self {
            tree,
            declarations,
            line_index,
            hunks,
        })
    }

    /// Resolve the post-change range `hunk`, which only inserts lines, against `pre_text`.
    fn locate(&self, hunk: LineRange, pre_text: &str) -> Located {
        let region = line_region(&self.line_index, hunk);
        let lines = ByteSpan {
            start: region.0,
            end: region.1,
        };
        if self.tree.has_error_within(lines) {
            return Located::Unmappable;
        }
        let point = self.hunks.to_pre_change(region.0, false);
        let Some(inserted) = inserted_text(self.tree.source(), region) else {
            return Located::Undeclared { point };
        };
        let Some(declaration) = innermost_declaration(&self.declarations, &inserted) else {
            return Located::Undeclared { point };
        };
        let Some(part) = pre_change_part(&self.hunks, declaration.full_span, pre_text) else {
            return Located::Undeclared { point };
        };
        let in_attributes = matches!(declaration.member, Some(MemberKind::Field | MemberKind::Variant))
            && self
                .tree
                .rust_member_form_start(declaration.full_span)
                .is_some_and(|form_start| inserted.content.0 < form_start);
        Located::Part {
            part,
            in_attributes,
            point,
        }
    }
}

/// The pre-change and post-change byte regions of every hunk of one file, in patch order.
struct HunkMap {
    /// `(pre-change region, post-change region)`; an empty region is the point a hunk sits at.
    regions: Vec<((usize, usize), (usize, usize))>,
}

impl HunkMap {
    fn new(change: &FileChange, pre: &LineIndex, post: &LineIndex) -> Self {
        let regions = change
            .pre_ranges
            .iter()
            .zip(&change.post_ranges)
            .map(|(pre_range, post_range)| (line_region(pre, *pre_range), line_region(post, *post_range)))
            .collect();
        Self { regions }
    }

    /// The pre-change offset of post-change `offset`. A byte after a hunk moves by what the hunks
    /// before it added or removed; one inside a hunk's changed text has no pre-change counterpart and
    /// maps to the start of the hunk's pre-change region, or its end when `toward_end`.
    fn to_pre_change(&self, offset: usize, toward_end: bool) -> usize {
        let mut mapped = offset;
        for ((pre_start, pre_end), (post_start, post_end)) in &self.regions {
            if *post_end <= offset {
                mapped = pre_end + (offset - post_end);
            } else if *post_start < offset {
                return if toward_end { *pre_end } else { *pre_start };
            } else {
                break;
            }
        }
        mapped
    }
}

/// The bytes `range` covers in the text `index` describes: the lines it names, or for a range with no
/// lines the point after the line it follows.
fn line_region(index: &LineIndex, range: LineRange) -> (usize, usize) {
    if range.count == 0 {
        let point = index.line_start(range.start + 1);
        (point, point)
    } else {
        (
            index.line_start(range.start),
            index.line_start(range.start + range.count),
        )
    }
}

/// The lines an insertion added to the post-change text, and the part of them between the first and
/// last non-blank byte.
#[derive(Debug, PartialEq, Eq)]
struct InsertedText {
    lines: (usize, usize),
    content: (usize, usize),
}

/// The text the post-change `lines` region inserted; `None` when every inserted line is blank.
fn inserted_text(post_text: &str, lines: (usize, usize)) -> Option<InsertedText> {
    let text = post_text.get(lines.0..lines.1)?;
    let trimmed = text.trim();
    let start = lines.0 + (text.len() - text.trim_start().len());
    (!trimmed.is_empty()).then_some(InsertedText {
        lines,
        content: (start, start + trimmed.len()),
    })
}

/// The innermost declaration whose span contains the inserted text and does not lie wholly inside it:
/// a declaration the insertion adds whole has no stored row, so the one enclosing it is used instead.
fn innermost_declaration<'a>(
    declarations: &'a [SyntaxDeclaration],
    inserted: &InsertedText,
) -> Option<&'a SyntaxDeclaration> {
    declarations
        .iter()
        .filter(|d| {
            let span = d.full_span;
            span.start <= inserted.content.0
                && inserted.content.1 <= span.end
                && !(inserted.lines.0 <= span.start && span.end <= inserted.lines.1)
        })
        .min_by_key(|d| d.full_span.end - d.full_span.start)
}

/// The pre-change bytes of the post-change declaration `span`, without the whitespace that borders
/// where the lines were inserted; `None` when nothing but whitespace is left.
fn pre_change_part(hunks: &HunkMap, span: ByteSpan, pre_text: &str) -> Option<(usize, usize)> {
    let start = hunks.to_pre_change(span.start, false);
    let end = hunks.to_pre_change(span.end, true);
    let text = pre_text.get(start..end)?;
    let (trimmed_start, trimmed_end) = (
        start + text.len() - text.trim_start().len(),
        start + text.trim_end().len(),
    );
    (trimmed_start < trimmed_end).then_some((trimmed_start, trimmed_end))
}

/// The seeds a range that only inserts lines selects: the innermost declaration containing `part`, the
/// pre-change bytes the insertion's declaration had, then the member chain when the lines are a
/// field's or variant's attributes.
fn insertion_seeds(overlapping: Vec<SymbolRow>, part: (usize, usize), in_attributes: bool) -> Vec<SymbolRow> {
    let candidates = drop_document_module(overlapping);
    let containing = candidates
        .iter()
        .filter(|c| span_of(c).0 <= part.0 && part.1 <= span_of(c).1)
        .cloned()
        .collect();
    let mut seeds = minimal_under_containment(containing);
    add_member_chain(&mut seeds, &candidates, &mut |_| in_attributes);
    seeds
}

/// The seeds a range that removes or replaces lines selects among the declarations it overlaps.
///
/// A candidate lying inside another candidate's touched header is dropped. Of the rest, a candidate
/// whose header the range touches is a seed, and so is one enclosing no other remaining candidate.
/// A seed field, variant, or class-level variable then seeds its enclosing declarations as
/// [`add_member_chain`] describes.
///
/// `member_form_start` gives, for a Rust field or variant row, the offset where its own declaration
/// form begins after its attributes; it is called only for a seed field or variant.
fn removal_seeds(
    overlapping: Vec<SymbolRow>,
    range: (usize, usize),
    member_form_start: &mut dyn FnMut(&SymbolRow) -> Option<usize>,
) -> Vec<SymbolRow> {
    let candidates = drop_document_module(overlapping);
    let touched: Vec<&SymbolRow> = candidates.iter().filter(|c| touches_header(c, range)).collect();
    let remaining: Vec<&SymbolRow> = candidates
        .iter()
        .filter(|c| !touched.iter().any(|t| inside_header(c, t)))
        .collect();
    let mut seeds: Vec<SymbolRow> = remaining
        .iter()
        .filter(|c| touches_header(c, range) || !remaining.iter().any(|other| encloses(c, other)))
        .map(|c| (*c).clone())
        .collect();
    add_member_chain(&mut seeds, &candidates, &mut |seed| {
        member_form_start(seed).is_some_and(|form_start| {
            let (start, _) = span_of(seed);
            start < form_start && range.0 < form_start && start < range.1
        })
    });
    seeds
}

/// Add the declarations a seed member also seeds to `seeds`. A change inside the attributes of a
/// field or variant seeds each enclosing candidate up to and including the first that is not a field
/// or variant. A class-level variable seeds its class; a module-level variable seeds nothing further.
///
/// `attributes_touched` says whether the change is inside a seed field's or variant's attributes; it
/// is called only for a seed field or variant.
fn add_member_chain(
    seeds: &mut Vec<SymbolRow>,
    candidates: &[SymbolRow],
    attributes_touched: &mut dyn FnMut(&SymbolRow) -> bool,
) {
    let field = MemberKind::Field.symbol_kind_tag();
    let variant = MemberKind::Variant.symbol_kind_tag();
    let variable = MemberKind::ClassVariable.symbol_kind_tag();
    let mut chained = Vec::new();
    for seed in seeds.iter() {
        let mut enclosing: Vec<&SymbolRow> = candidates.iter().filter(|c| encloses(c, seed)).collect();
        enclosing.sort_by_key(|c| span_of(c).1 - span_of(c).0);
        if (seed.kind == field || seed.kind == variant) && attributes_touched(seed) {
            for outer in enclosing {
                chained.push(outer.clone());
                if outer.kind != field && outer.kind != variant {
                    break;
                }
            }
        } else if seed.kind == variable
            && let Some(class) = enclosing.first().filter(|c| c.kind == CLASS_KIND)
        {
            chained.push((*class).clone());
        }
    }
    for row in chained {
        if !seeds.iter().any(|s| s.canonical_id == row.canonical_id) {
            seeds.push(row);
        }
    }
}

/// The stored kind of a class, the only declaration a class-level variable sits directly inside.
const CLASS_KIND: &str = "type";

fn span_of(row: &SymbolRow) -> (usize, usize) {
    row.span.expect("query selects span_start IS NOT NULL")
}

/// Whether `range` intersects `[span start, header end)` of `row`.
fn touches_header(row: &SymbolRow, range: (usize, usize)) -> bool {
    let header_end = row.header_end.map_or(0, |(offset, _)| offset);
    range.0 < header_end && span_of(row).0 < range.1
}

/// Whether `row`'s span lies inside the header of `outer`, a declaration with a different span.
fn inside_header(row: &SymbolRow, outer: &SymbolRow) -> bool {
    let (start, end) = span_of(row);
    let header_end = outer.header_end.map_or(0, |(offset, _)| offset);
    span_of(outer) != (start, end) && span_of(outer).0 <= start && end <= header_end
}

/// Whether `outer`'s span contains `inner`'s and is not equal to it. Same-descriptor twins have equal
/// spans and so never enclose each other.
fn encloses(outer: &SymbolRow, inner: &SymbolRow) -> bool {
    let (outer, inner) = (span_of(outer), span_of(inner));
    outer.0 <= inner.0 && inner.1 <= outer.1 && outer != inner
}

/// The mode label an answer reports.
fn mode_label(mode: &SeedMode) -> &'static str {
    match mode {
        SeedMode::WorkingTree => "working_tree",
        SeedMode::Staged => "staged",
        SeedMode::Revspec(_) => "range",
    }
}

/// Build the recovery recipe for an approximate answer: the shell steps that build a throwaway
/// index at `request.base_revision` and re-run the same query against it — never against
/// `request.db`, the index this answer was drawn from, since a query must not hand the caller a
/// procedure whose side effect destroys the state it just read (design decision
/// `RecoveryNeverTouchesTheQueriedIndex`).
///
/// For a revision-range seed (`request.range_head.is_some()`), a second worktree is materialized at
/// the range's head and the re-query runs from it in a subshell: reverting the range's diff from
/// anywhere but the head yields a hybrid no index can match, so only a re-run from the head's tree
/// reconstructs the base and lets the procedure actually converge (design decision
/// `RangeRecoveryQueriesFromTheRangeHead`). Untracked files belong to neither commit a range
/// straddles, so the copy step is skipped for a range.
///
/// The recipe is emitted, never executed — `impact` is a query and must not mutate anything.
fn recovery_recipe(request: &ImpactRequest<'_>) -> RecoveryRecipe {
    // The throwaway paths are named through a shell variable rather than baked in, so the recipe
    // honors `TMPDIR` where a per-user temporary directory is the convention — and where a bare
    // `/tmp` may not be writable at all — while staying one paste-able block. The name is
    // deterministic rather than random, so the recipe is reproducible.
    let mut steps = Vec::new();
    steps.push(format!(
        "C10R_TMP=\"${{TMPDIR:-/tmp}}/c10r-exact-{}\"",
        &request.base_revision[..request.base_revision.len().min(8)]
    ));
    // Shell words that expand to the throwaway worktree and its index. The index sits beside the
    // worktree and is never `request.db`: the range re-run step below changes directory, so a
    // relative `--db` would break, and building into the caller's live index would replace it with
    // one built at a historical revision.
    let tmp = "\"$C10R_TMP\"";
    let tmp_db = "\"$C10R_TMP.db\"";
    let tmp_head = request.range_head.map(|_| "\"$C10R_TMP_HEAD\"");
    if let Some(head) = request.range_head {
        steps.push(format!(
            "C10R_TMP_HEAD=\"${{TMPDIR:-/tmp}}/c10r-exact-{}-head\"",
            &head[..head.len().min(8)]
        ));
    }

    steps.push(format!("git worktree add {tmp} {}", shell_quote(request.base_revision)));
    if let (Some(head), Some(tmp_head)) = (request.range_head, tmp_head) {
        steps.push(format!("git worktree add {tmp_head} {}", shell_quote(head)));
    }

    if tmp_head.is_none() && !request.untracked_sources.is_empty() {
        // Each untracked source is a shell-quoted word in the loop's list, never spliced in by
        // textual substitution, so a name carrying a space or a quote cannot break the command; `--`
        // guards both `dirname` and `cp` against an option-looking name. The destination expands
        // from the variable set above, inside the double quotes that already protect it.
        let names: Vec<String> = request.untracked_sources.iter().map(|f| shell_quote(f)).collect();
        steps.push(format!(
            "for f in {}; do mkdir -p \"$C10R_TMP/$(dirname -- \"$f\")\" && cp -- \"$f\" \"$C10R_TMP/$f\"; done",
            names.join(" ")
        ));
    }

    steps.push(
        "# --workspace is load-bearing: build derives the workspace identity from the root directory name, so a \
         worktree in a differently-named directory would namespace symbols wrongly and every seed lookup would miss."
            .to_string(),
    );
    // The workspace's own directory inside the worktree, not the repository root: a workspace below
    // the root would otherwise be rebuilt from the wrong tree.
    let build_target = with_prefix(tmp, request.prefix);
    steps.push(format!(
        "c10r build {build_target} --db {tmp_db} --workspace {}",
        shell_quote(request.workspace)
    ));

    let mode_args = match request.mode {
        SeedMode::WorkingTree => None,
        SeedMode::Staged => Some("--staged".to_string()),
        SeedMode::Revspec(spec) => Some(shell_quote(spec)),
    };
    let mut rerun = "c10r impact".to_string();
    if let Some(args) = mode_args {
        rerun.push(' ');
        rerun.push_str(&args);
    }
    // The re-run reproduces every answer-shaping parameter of the original question — the order
    // selector included, or a caller who asked for `unranked` would get back an "exact" answer
    // whose first bounded page is ordered by the ranked default they did not ask for.
    rerun.push_str(&format!(
        " --depth {} --order {} --db {tmp_db}",
        request.depth,
        request.order.label()
    ));
    if !request.paths.is_empty() {
        rerun.push_str(" -- ");
        let quoted: Vec<String> = request
            .paths
            .iter()
            .map(|p| shell_quote(&p.to_string_lossy()))
            .collect();
        rerun.push_str(&quoted.join(" "));
    }

    if let Some(tmp_head) = tmp_head {
        steps.push(
            "# reverting the range's diff only reconstructs the base from a worktree at the range's \
             head; re-running from the original workspace would recompute the same unreconstructable hybrid"
                .to_string(),
        );
        // The workspace's own directory inside the head worktree, for the same reason the build step
        // targets it inside the base worktree: the re-run's discovered set must be the workspace's
        // sources, not the repository root's, or its pre-change hash could never match an index built
        // over the workspace subtree and the procedure would never converge.
        steps.push(format!("( cd {} && {rerun} )", with_prefix(tmp_head, request.prefix)));
    } else {
        steps.push(
            "# re-run from the original workspace directory, not the worktree — the in-flight edits live there"
                .to_string(),
        );
        steps.push(rerun);
    }

    // `--force` because the copy step deliberately leaves untracked files in the worktree, and a
    // plain `git worktree remove` refuses to delete a worktree carrying any. Discarding these is the
    // whole intent: the worktree is a throwaway this recipe created moments earlier at a temporary
    // path, holding nothing the caller did not already have.
    steps.push(format!("git worktree remove --force {tmp}"));
    if let Some(tmp_head) = tmp_head {
        steps.push(format!("git worktree remove --force {tmp_head}"));
    }
    steps.push(format!("rm -f {tmp_db}"));

    RecoveryRecipe {
        base_revision: request.base_revision.to_string(),
        db: tmp_db.to_string(),
        workspace: request.workspace.to_string(),
        steps,
    }
}

/// The workspace's own directory inside a throwaway worktree, as a shell word: `worktree` alone when
/// the workspace *is* the repository root, and the worktree with the workspace's repository-relative
/// `prefix` appended otherwise.
///
/// The prefix is appended as its own quoted word beside the expanded variable, so adjacent-quote
/// concatenation keeps it literal.
fn with_prefix(worktree: &str, prefix: &str) -> String {
    if prefix.is_empty() {
        worktree.to_string()
    } else {
        format!("{worktree}{}", shell_quote(&format!("/{prefix}")))
    }
}

/// Quote `value` as a single shell word: wrap it in single quotes, escaping an embedded single quote
/// as `'\''`, so a path or revision containing a space or a quote cannot break the emitted line.
pub(crate) fn shell_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for c in value.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::join::JoinAccounting;
    use crate::graph::range::LineColumn;
    use crate::graph::store::{EdgeKind, GraphStore, IndexMetadata, PersistedClass};
    use crate::identity::WorkspaceId;
    use crate::query::HorizonDisclosure;
    use crate::query::diff::{ChangeKind, LineRange};
    use crate::query::output::Outcome;
    use crate::semantic::model::AnalyzerProvenance;

    /// An in-workspace symbol row with a definition span whose header is its whole span, minimal in
    /// every other field.
    fn symbol_at(id: &str, document: &str, start: usize, end: usize) -> SymbolRow {
        SymbolRow {
            header_end: Some((end, LineColumn { line: 1, column: 1 })),
            ..plain_row(id, document, start, end)
        }
    }

    /// A braced declaration of `text` over `start..end`, whose header ends where its body's `{` begins.
    fn braced_at(id: &str, document: &str, text: &str, start: usize, end: usize) -> SymbolRow {
        let body = start + text[start..end].find('{').expect("a braced declaration");
        SymbolRow {
            header_end: Some((body, LineColumn { line: 1, column: 1 })),
            ..plain_row(id, document, start, end)
        }
    }

    /// A document's own module row: a definition span and no header end.
    fn module_at(id: &str, document: &str, start: usize, end: usize) -> SymbolRow {
        plain_row(id, document, start, end)
    }

    fn plain_row(id: &str, document: &str, start: usize, end: usize) -> SymbolRow {
        SymbolRow {
            canonical_id: CanonicalId::from_raw(id.to_string()),
            display_name: id.rsplit("::").next().unwrap_or(id).to_string(),
            kind: "function".to_string(),
            class: PersistedClass::InWorkspace,
            document_path: Some(document.to_string()),
            span: Some((start, end)),
            line_column: None,
            header_end: None,
            span_text: None,
            signature_text: None,
            interface_text: None,
            duplicated: false,
            test_rule: None,
        }
    }

    fn write_metadata(store: &GraphStore, content_hash: &str) {
        store
            .write_metadata(&IndexMetadata {
                workspace_id: WorkspaceId::new("ws"),
                workspace_root: Some("/ws".to_string()),
                provenance: AnalyzerProvenance {
                    analyzer_name: "test".to_string(),
                    analyzer_version: "0".to_string(),
                },
                content_hash: content_hash.to_string(),
                accounting: JoinAccounting::default(),
                environment: None,
                chunk_params: Default::default(),
                targets: Default::default(),
            })
            .unwrap();
    }

    fn engine<'a>(store: &'a GraphStore, content_hash: &str) -> QueryEngine<'a> {
        QueryEngine::new(
            store,
            AnalyzerProvenance {
                analyzer_name: "test".to_string(),
                analyzer_version: "0".to_string(),
            },
            content_hash.to_string(),
            None,
        )
    }

    fn modified_change(pre_path: &str, ranges: Vec<LineRange>) -> FileChange {
        FileChange {
            kind: ChangeKind::Modified,
            pre_path: Some(pre_path.to_string()),
            post_path: Some(pre_path.to_string()),
            pre_ranges: ranges,
            post_ranges: Vec::new(),
        }
    }

    static NO_POST_CONTENTS: BTreeMap<String, String> = BTreeMap::new();

    /// A change whose only hunk inserts `added` after pre-change line `after_line` of `pre_text`, with
    /// the post-change text that insertion produces.
    fn insertion(pre_text: &str, after_line: u32, added: &str) -> (FileChange, BTreeMap<String, String>) {
        let point = LineIndex::new(pre_text).line_start(after_line + 1);
        let post_text = format!("{}{added}{}", &pre_text[..point], &pre_text[point..]);
        let post_start = post_text[..point].matches('\n').count() as u32 + 1;
        let mut change = modified_change(
            "doc.rs",
            vec![LineRange {
                start: after_line,
                count: 0,
            }],
        );
        change.post_ranges = vec![LineRange {
            start: post_start,
            count: added.matches('\n').count() as u32,
        }];
        (change, BTreeMap::from([("doc.rs".to_string(), post_text)]))
    }

    fn request<'a>(
        changes: &'a [FileChange],
        pre_contents: &'a BTreeMap<String, String>,
        pre_change_hash: &'a str,
        index_hash: &'a str,
    ) -> ImpactRequest<'a> {
        ImpactRequest {
            mode: &SeedMode::WorkingTree,
            paths: &[],
            base_revision: "abcdef0123456789",
            changes,
            pre_contents,
            post_contents: &NO_POST_CONTENTS,
            language: Language::Rust,
            pre_change_hash,
            index_hash,
            db: "index.db",
            workspace: "ws",
            prefix: "",
            reconstructible: true,
            untracked_sources: &[],
            range_head: None,
            depth: 1,
            order: OrderMode::Unranked,
        }
    }

    // A file's whole text, a method inside a type inside a file module: three nested spans, plus a
    // second sibling method, laid out so byte offsets are easy to reason about.
    struct Fixture {
        store: GraphStore,
        text: String,
    }

    fn build_fixture() -> Fixture {
        let store = GraphStore::open_in_memory().unwrap();
        let text = "mod m {\nimpl T {\nfn one() {\n  body1\n}\nfn two() {\n  body2\n}\n}\n}\n".to_string();
        // module spans the whole file.
        store
            .insert_symbol(&module_at("ws::doc::m", "doc.rs", 0, text.len()))
            .unwrap();
        let type_start = text.find("impl T").unwrap();
        let type_end = text.rfind("}\n}\n").unwrap() + "}\n".len(); // ends after the type's closing brace
        store
            .insert_symbol(&braced_at("ws::doc::m::T", "doc.rs", &text, type_start, type_end))
            .unwrap();
        let one_start = text.find("fn one").unwrap();
        let one_end = text.find("fn two").unwrap();
        store
            .insert_symbol(&braced_at("ws::doc::m::T::one", "doc.rs", &text, one_start, one_end))
            .unwrap();
        let two_start = text.find("fn two").unwrap();
        let two_end = type_end - "}\n".len();
        store
            .insert_symbol(&braced_at("ws::doc::m::T::two", "doc.rs", &text, two_start, two_end))
            .unwrap();
        Fixture { store, text }
    }

    // The seed rule: a hunk inside a method seeds the method, not its enclosing type nor the
    // file-spanning module.
    #[test]
    fn hunk_inside_a_method_seeds_only_the_method() {
        let fixture = build_fixture();
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        // A hunk touching the `body1` line inside `one`.
        let body1_line = fixture.text.lines().position(|l| l.contains("body1")).unwrap() as u32 + 1;
        let change = modified_change(
            "doc.rs",
            vec![LineRange {
                start: body1_line,
                count: 1,
            }],
        );
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("doc.rs".to_string(), fixture.text.clone());
        let req = request(&changes, &pre_contents, hash, hash);

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        let report = &results[0];
        assert_eq!(report.seeds.len(), 1, "{:?}", report.seeds);
        assert_eq!(report.seeds[0].symbol.canonical_id.as_str(), "ws::doc::m::T::one");
        assert_eq!(report.seed_outcome, SeedOutcome::Seeded);
    }

    // A hunk straddling two methods seeds both.
    #[test]
    fn hunk_straddling_two_methods_seeds_both() {
        let fixture = build_fixture();
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        let one_line = fixture.text.lines().position(|l| l.contains("fn one")).unwrap() as u32 + 1;
        let two_line = fixture.text.lines().position(|l| l.contains("body2")).unwrap() as u32 + 1;
        let count = two_line - one_line + 1;
        let change = modified_change("doc.rs", vec![LineRange { start: one_line, count }]);
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("doc.rs".to_string(), fixture.text.clone());
        let req = request(&changes, &pre_contents, hash, hash);

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        let mut ids: Vec<&str> = results[0]
            .seeds
            .iter()
            .map(|s| s.symbol.canonical_id.as_str())
            .collect();
        ids.sort();
        assert_eq!(ids, vec!["ws::doc::m::T::one", "ws::doc::m::T::two"]);
    }

    // A hunk in the gap between declarations — overlapping only the file-spanning module — seeds
    // nothing and produces no unmappable region.
    #[test]
    fn hunk_in_the_gap_seeds_nothing_and_is_not_unmappable() {
        let fixture = build_fixture();
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        // Line 1 is `mod m {`, outside the type and both methods, inside only the module.
        let change = modified_change("doc.rs", vec![LineRange { start: 1, count: 1 }]);
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("doc.rs".to_string(), fixture.text.clone());
        let req = request(&changes, &pre_contents, hash, hash);

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        assert!(results[0].seeds.is_empty());
        assert!(results[0].unmappable.is_empty());
        assert_eq!(results[0].seed_outcome, SeedOutcome::NoIndexedSymbolTouched);
    }

    /// Two adjacent, non-nested declarations (`one` then `two`), with or without a blank line between
    /// them, so an insertion anchor can be placed on an interior line, on the first declaration's own
    /// final line, or in the gap.
    struct AdjacentFixture {
        store: GraphStore,
        text: String,
    }

    fn build_adjacent_fixture(blank_line_between: bool) -> AdjacentFixture {
        let store = GraphStore::open_in_memory().unwrap();
        let text = if blank_line_between {
            "fn one() {\n    body1\n}\n\nfn two() {\n    body2\n}\n".to_string()
        } else {
            "fn one() {\n    body1\n}\nfn two() {\n    body2\n}\n".to_string()
        };
        let one_start = text.find("fn one").unwrap();
        let two_start = text.find("fn two").unwrap();
        // `one`'s span ends right after its own closing brace line — at `two`'s start when the two
        // are adjacent, or at the start of the blank line when one separates them.
        let one_end = if blank_line_between {
            text.find("}\n\n").unwrap() + "}\n".len()
        } else {
            two_start
        };
        store
            .insert_symbol(&braced_at("ws::doc::one", "doc.rs", &text, one_start, one_end))
            .unwrap();
        store
            .insert_symbol(&braced_at("ws::doc::two", "doc.rs", &text, two_start, text.len()))
            .unwrap();
        AdjacentFixture { store, text }
    }

    // An insertion on an interior line of a declaration's body seeds that declaration.
    #[test]
    fn insertion_inside_a_method_body_still_seeds_it() {
        let fixture = build_adjacent_fixture(false);
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        let body1_line = fixture.text.lines().position(|l| l.contains("body1")).unwrap() as u32 + 1;
        let (change, post_contents) = insertion(&fixture.text, body1_line, "    added();\n");
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("doc.rs".to_string(), fixture.text.clone());
        let req = ImpactRequest {
            post_contents: &post_contents,
            ..request(&changes, &pre_contents, hash, hash)
        };

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        let ids: Vec<&str> = results[0]
            .seeds
            .iter()
            .map(|s| s.symbol.canonical_id.as_str())
            .collect();
        assert_eq!(ids, vec!["ws::doc::one"], "{:?}", results[0]);
    }

    // A declaration inserted immediately after another one's closing brace — no blank line between —
    // seeds neither: no declaration present before the change contains it.
    #[test]
    fn insertion_immediately_after_a_declaration_seeds_neither() {
        let fixture = build_adjacent_fixture(false);
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        // Line 3 is `one`'s closing brace; the insertion follows it.
        let close_line = fixture.text.lines().position(|l| l == "}").unwrap() as u32 + 1;
        let (change, post_contents) = insertion(&fixture.text, close_line, "fn added() {}\n");
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("doc.rs".to_string(), fixture.text.clone());
        let req = ImpactRequest {
            post_contents: &post_contents,
            ..request(&changes, &pre_contents, hash, hash)
        };

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        assert!(results[0].seeds.is_empty(), "{:?}", results[0]);
    }

    // The same insertion point, but with a blank line separating the two declarations, still seeds
    // neither — source formatting must not decide whether a neighbour's dependents get reported.
    #[test]
    fn insertion_after_a_declaration_with_a_blank_line_between_seeds_neither() {
        let fixture = build_adjacent_fixture(true);
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        // The blank line is line 4; the insertion follows it.
        let blank_line = fixture.text.lines().position(|l| l.is_empty()).unwrap() as u32 + 1;
        let (change, post_contents) = insertion(&fixture.text, blank_line, "fn added() {}\n");
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("doc.rs".to_string(), fixture.text.clone());
        let req = ImpactRequest {
            post_contents: &post_contents,
            ..request(&changes, &pre_contents, hash, hash)
        };

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        assert!(results[0].seeds.is_empty(), "{:?}", results[0]);
    }

    // An insertion whose file has no post-change content is disclosed as unmappable, and seeds nothing.
    #[test]
    fn an_insertion_without_post_change_content_is_unmappable() {
        let fixture = build_adjacent_fixture(false);
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        let body1_line = fixture.text.lines().position(|l| l.contains("body1")).unwrap() as u32 + 1;
        let (change, _) = insertion(&fixture.text, body1_line, "    added();\n");
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("doc.rs".to_string(), fixture.text.clone());
        let req = request(&changes, &pre_contents, hash, hash);

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        assert!(results[0].seeds.is_empty(), "{:?}", results[0]);
        assert_eq!(results[0].unmappable.len(), 1, "{:?}", results[0]);
        assert_eq!(results[0].seed_outcome, SeedOutcome::NoneResolvable);
    }

    // A removal spanning a whole declaration is a real edit to that declaration's own text, so it
    // seeds it.
    #[test]
    fn removal_spanning_a_declaration_is_unaffected() {
        let fixture = build_adjacent_fixture(false);
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        // Lines 1-3 are exactly `one`'s span.
        let change = modified_change("doc.rs", vec![LineRange { start: 1, count: 3 }]);
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("doc.rs".to_string(), fixture.text.clone());
        let req = request(&changes, &pre_contents, hash, hash);

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        let ids: Vec<&str> = results[0]
            .seeds
            .iter()
            .map(|s| s.symbol.canonical_id.as_str())
            .collect();
        assert_eq!(ids, vec!["ws::doc::one"], "{:?}", results[0]);
    }

    // A declaration touched by two hunks appears once.
    #[test]
    fn declaration_touched_by_two_hunks_appears_once() {
        let fixture = build_fixture();
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        let body1_line = fixture.text.lines().position(|l| l.contains("body1")).unwrap() as u32 + 1;
        let one_line = fixture.text.lines().position(|l| l.contains("fn one")).unwrap() as u32 + 1;
        let change = modified_change(
            "doc.rs",
            vec![
                LineRange {
                    start: one_line,
                    count: 1,
                },
                LineRange {
                    start: body1_line,
                    count: 1,
                },
            ],
        );
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("doc.rs".to_string(), fixture.text.clone());
        let req = request(&changes, &pre_contents, hash, hash);

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        assert_eq!(results[0].seeds.len(), 1);
    }

    // Two symbols with identical spans both survive the minimality filter: a same-descriptor twin
    // pair, neither of which strictly contains the other, so neither is dropped. The twins' shared
    // span is narrower than the file, so the whole-file-span exclusion never enters into it — this
    // test isolates the minimality rule alone.
    #[test]
    fn identical_spans_both_survive_minimality() {
        let store = GraphStore::open_in_memory().unwrap();
        let doc = "aaaa fn twin() { body } bbbb\n".to_string();
        let start = doc.find("fn twin").unwrap();
        let end = doc.find('}').unwrap() + 1;
        store
            .insert_symbol(&braced_at("ws::doc::twin#0", "doc.rs", &doc, start, end))
            .unwrap();
        store
            .insert_symbol(&braced_at("ws::doc::twin#1", "doc.rs", &doc, start, end))
            .unwrap();
        let hash = "h";
        write_metadata(&store, hash);
        let engine = engine(&store, hash);

        let change = modified_change("doc.rs", vec![LineRange { start: 1, count: 1 }]);
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("doc.rs".to_string(), doc);
        let req = request(&changes, &pre_contents, hash, hash);

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        let mut ids: Vec<&str> = results[0]
            .seeds
            .iter()
            .map(|s| s.symbol.canonical_id.as_str())
            .collect();
        ids.sort();
        assert_eq!(ids, vec!["ws::doc::twin#0", "ws::doc::twin#1"]);
    }

    // A range in a document the index does not hold records an unmappable region; a range in a held
    // document that hits no declaration does not.
    #[test]
    fn unmappable_region_recorded_only_for_an_unheld_document() {
        let fixture = build_fixture();
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        let unheld_text = "line one\nline two\n".to_string();
        let change = modified_change("other.rs", vec![LineRange { start: 1, count: 1 }]);
        let changes = vec![change];
        let mut pre_contents = BTreeMap::new();
        pre_contents.insert("other.rs".to_string(), unheld_text);
        let req = request(&changes, &pre_contents, hash, hash);

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        assert_eq!(results[0].unmappable.len(), 1);
        assert_eq!(results[0].seed_outcome, SeedOutcome::NoneResolvable);
    }

    // A `pre_path` the boundary could not read at all (no entry in `pre_contents`) records one
    // whole-file unmappable region at `(0, 0)`, since there is no content to derive per-range byte
    // offsets from — distinct from the held-document and unheld-document cases above, which both
    // have content to index into.
    #[test]
    fn unreadable_pre_change_content_records_a_whole_file_unmappable_region() {
        let fixture = build_fixture();
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        let change = modified_change("doc.rs", vec![LineRange { start: 1, count: 1 }]);
        let changes = vec![change];
        // `pre_contents` carries no entry for "doc.rs" at all, even though the store holds it.
        let pre_contents = BTreeMap::new();
        let req = request(&changes, &pre_contents, hash, hash);

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        assert_eq!(results[0].unmappable.len(), 1);
        assert_eq!(results[0].unmappable[0].document_path, "doc.rs");
        assert_eq!(results[0].unmappable[0].span_start, 0);
        assert_eq!(results[0].unmappable[0].span_end, 0);
        // Without the pre-change text there is no line or column to report.
        assert_eq!(results[0].unmappable[0].line_column, LineColumns::default());
        assert_eq!(results[0].seed_outcome, SeedOutcome::NoneResolvable);
    }

    // A file the change added contributes no seed.
    #[test]
    fn added_file_contributes_no_seed() {
        let fixture = build_fixture();
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);

        let change = FileChange {
            kind: ChangeKind::Added,
            pre_path: None,
            post_path: Some("new.rs".to_string()),
            pre_ranges: vec![LineRange { start: 0, count: 0 }],
            post_ranges: vec![LineRange { start: 1, count: 1 }],
        };
        let changes = vec![change];
        let pre_contents = BTreeMap::new();
        let req = request(&changes, &pre_contents, hash, hash);

        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        assert!(results[0].seeds.is_empty());
        assert!(results[0].unmappable.is_empty());
        assert_eq!(results[0].seed_outcome, SeedOutcome::NoIndexedSymbolTouched);
    }

    // The dependents union: a dependent reachable from two seeds appears once at its shortest
    // distance; the horizon disclosure is `BeyondBound` when a merged row exceeds the depth bound
    // and `EndsWithinBound` when none does.
    #[test]
    fn dependents_union_dedupes_and_discloses_the_bound() {
        let store = GraphStore::open_in_memory().unwrap();
        let seed_a = CanonicalId::from_raw("ws::a");
        let seed_b = CanonicalId::from_raw("ws::b");
        let dep = CanonicalId::from_raw("ws::dep");
        let far = CanonicalId::from_raw("ws::far");
        for row in [
            symbol_at("ws::a", "doc.rs", 0, 5),
            symbol_at("ws::b", "doc.rs", 10, 15),
            symbol_at("ws::dep", "doc.rs", 20, 25),
            symbol_at("ws::far", "doc.rs", 30, 35),
        ] {
            store.insert_symbol(&row).unwrap();
        }
        // dep depends on both a and b (reachable from both seeds at depth 1).
        store.insert_edge(EdgeKind::Uses, &dep, &seed_a).unwrap();
        store.insert_edge(EdgeKind::Uses, &dep, &seed_b).unwrap();
        // far depends on dep, at depth 2 from either seed.
        store.insert_edge(EdgeKind::Uses, &far, &dep).unwrap();

        let hash = "h";
        write_metadata(&store, hash);
        let engine = engine(&store, hash);

        let report = engine
            .union_dependents([&seed_a, &seed_b].into_iter(), 1, OrderMode::Unranked)
            .unwrap();
        assert_eq!(report.detail.len(), 1, "{:?}", report.detail);
        assert_eq!(report.detail[0].symbol.canonical_id, dep);
        assert_eq!(report.detail[0].distance, 1);
        assert_eq!(report.beyond_bound.len(), 1);
        assert_eq!(report.disclosure, HorizonDisclosure::BeyondBound);

        // With a depth bound covering both hops, reach ends within bound.
        let report = engine
            .union_dependents([&seed_a, &seed_b].into_iter(), 2, OrderMode::Unranked)
            .unwrap();
        assert_eq!(report.disclosure, HorizonDisclosure::EndsWithinBound);
        assert_eq!(report.detail.len(), 2);
    }

    // _(Ranked ordering of dependents: impact answers order each layer by importance)_ — the
    // multi-seed union is its own write-site for the ranked ordering: with two seeds whose
    // same-distance dependents differ in codebase-wide importance, the ranked union orders the
    // layer most-important-first while the unranked union keeps identity order.
    #[test]
    fn ranked_union_orders_each_layer_by_importance() {
        let store = GraphStore::open_in_memory().unwrap();
        let seed_a = CanonicalId::from_raw("ws::sa");
        let seed_b = CanonicalId::from_raw("ws::sb");
        for (name, span) in [
            ("ws::sa", 0),
            ("ws::sb", 10),
            ("ws::a_leaf", 20),
            ("ws::z_hub", 30),
            ("ws::u1", 40),
            ("ws::u2", 50),
            ("ws::u3", 60),
        ] {
            store.insert_symbol(&symbol_at(name, "doc.rs", span, span + 5)).unwrap();
        }
        // Both dependents sit at distance 1 (one per seed) under the same edge kind; only their
        // codebase-wide importance differs — three further symbols use `z_hub`.
        let a_leaf = CanonicalId::from_raw("ws::a_leaf");
        let z_hub = CanonicalId::from_raw("ws::z_hub");
        store.insert_edge(EdgeKind::Uses, &a_leaf, &seed_a).unwrap();
        store.insert_edge(EdgeKind::Uses, &z_hub, &seed_b).unwrap();
        for user in ["ws::u1", "ws::u2", "ws::u3"] {
            store
                .insert_edge(EdgeKind::Uses, &CanonicalId::from_raw(user), &z_hub)
                .unwrap();
        }

        let hash = "h";
        write_metadata(&store, hash);
        let engine = engine(&store, hash);

        let ids_under = |order: OrderMode| -> Vec<String> {
            engine
                .union_dependents([&seed_a, &seed_b].into_iter(), 1, order)
                .unwrap()
                .detail
                .iter()
                .map(|d| d.symbol.canonical_id.as_str().to_string())
                .collect()
        };
        assert_eq!(
            ids_under(OrderMode::Ranked),
            vec!["ws::z_hub", "ws::a_leaf"],
            "the ranked layer is most-important-first"
        );
        assert_eq!(
            ids_under(OrderMode::Unranked),
            vec!["ws::a_leaf", "ws::z_hub"],
            "the unranked layer keeps identity order"
        );
    }

    // Multi-seed detailed rows keep the single-seed order — distance, then the fixed kind order,
    // then identity — the ordering continuation tokens bind to. The identities are chosen so a plain
    // identity sort would disagree with the kind order.
    #[test]
    fn dependents_union_orders_rows_like_a_single_seed_answer() {
        let store = GraphStore::open_in_memory().unwrap();
        let seed_1 = CanonicalId::from_raw("ws::s1");
        let seed_2 = CanonicalId::from_raw("ws::s2");
        for (name, span) in [
            ("ws::s1", 0),
            ("ws::s2", 10),
            ("ws::zz", 20),
            ("ws::aa", 30),
            ("ws::mm", 40),
            ("ws::bb", 50),
        ] {
            store.insert_symbol(&symbol_at(name, "doc.rs", span, span + 5)).unwrap();
        }
        store
            .insert_edge(EdgeKind::Uses, &CanonicalId::from_raw("ws::zz"), &seed_1)
            .unwrap();
        store
            .insert_edge(EdgeKind::Imports, &CanonicalId::from_raw("ws::aa"), &seed_2)
            .unwrap();
        store
            .insert_edge(EdgeKind::TypeHierarchy, &CanonicalId::from_raw("ws::mm"), &seed_1)
            .unwrap();
        store
            .insert_edge(
                EdgeKind::Uses,
                &CanonicalId::from_raw("ws::bb"),
                &CanonicalId::from_raw("ws::zz"),
            )
            .unwrap();

        let hash = "h";
        write_metadata(&store, hash);
        let engine = engine(&store, hash);

        let report = engine
            .union_dependents([&seed_1, &seed_2].into_iter(), 2, OrderMode::Unranked)
            .unwrap();
        let ordered: Vec<(&str, u32, &str)> = report
            .detail
            .iter()
            .map(|d| (d.symbol.canonical_id.as_str(), d.distance, d.kind.tag()))
            .collect();
        assert_eq!(
            ordered,
            vec![
                ("ws::zz", 1, "uses"),
                ("ws::aa", 1, "imports"),
                ("ws::mm", 1, "type_hierarchy"),
                ("ws::bb", 2, "uses"),
            ],
            "distance, then kind order, then identity"
        );
    }

    // A multi-seed union whose reach extends to the internal horizon discloses the cut: a dependent
    // at the horizon distance means deeper reach may exist unexplored, and that outranks the
    // beyond-bound disclosure the other seed's shallow reach would produce.
    #[test]
    fn dependents_union_discloses_a_horizon_cut() {
        let store = GraphStore::open_in_memory().unwrap();
        let seed_1 = CanonicalId::from_raw("ws::s1");
        let seed_2 = CanonicalId::from_raw("ws::s2");
        store.insert_symbol(&symbol_at("ws::s1", "doc.rs", 0, 5)).unwrap();
        store.insert_symbol(&symbol_at("ws::s2", "doc.rs", 10, 15)).unwrap();
        store.insert_symbol(&symbol_at("ws::near", "doc.rs", 20, 25)).unwrap();
        store
            .insert_edge(EdgeKind::Uses, &CanonicalId::from_raw("ws::near"), &seed_2)
            .unwrap();
        // A chain hanging off seed 1 exactly `DEPENDENTS_HORIZON` links deep: its last member is
        // reached at the horizon distance, so the walk may have stopped short of deeper reach.
        let mut below = seed_1.clone();
        for i in 1..=DEPENDENTS_HORIZON {
            let id = format!("ws::c{i}");
            store
                .insert_symbol(&symbol_at(
                    &id,
                    "doc.rs",
                    (30 + 10 * i) as usize,
                    (35 + 10 * i) as usize,
                ))
                .unwrap();
            let link = CanonicalId::from_raw(id);
            store.insert_edge(EdgeKind::Uses, &link, &below).unwrap();
            below = link;
        }

        let hash = "h";
        write_metadata(&store, hash);
        let engine = engine(&store, hash);

        let report = engine
            .union_dependents([&seed_1, &seed_2].into_iter(), 1, OrderMode::Unranked)
            .unwrap();
        assert_eq!(report.disclosure, HorizonDisclosure::CutAtHorizon);
        // The detailed rows still hold both seeds' distance-one reach.
        let names: Vec<&str> = report.detail.iter().map(|d| d.symbol.canonical_id.as_str()).collect();
        assert_eq!(names, vec!["ws::c1", "ws::near"], "{names:?}");
    }

    // `Exactness` is `Exact` when the two hashes match and `Approximate` otherwise, and `recovery` is
    // present exactly on the approximate answer.
    #[test]
    fn exactness_and_recovery_track_the_hash_comparison() {
        let fixture = build_fixture();
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();

        let exact_req = request(&changes, &pre_contents, hash, hash);
        let answer = engine.impact(&exact_req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        // An exact answer carries the label and no recipe; the type admits no other pairing, so the
        // label alone is the whole assertion.
        assert_eq!(results[0].exactness, Exactness::Exact);

        let approx_req = request(&changes, &pre_contents, "different", hash);
        let answer = engine.impact(&approx_req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        assert!(
            results[0].exactness.is_approximate(),
            "an approximate answer carries the label and its recipe together"
        );
    }

    // `Exactness::Exact` requires reconstructibility too: a hash match produced by a lossy
    // pre-change substitution (`reconstructible: false` stands in for that condition) still grades
    // approximate — a hash match alone does not certify that this workspace can reconstruct the
    // pre-change side the hash was computed against.
    #[test]
    fn exactness_requires_reconstructibility_even_when_the_hash_matches() {
        let fixture = build_fixture();
        let hash = "h";
        write_metadata(&fixture.store, hash);
        let engine = engine(&fixture.store, hash);
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();

        let mut req = request(&changes, &pre_contents, hash, hash);
        req.reconstructible = false;
        let answer = engine.impact(&req).unwrap();
        let Outcome::Found { results } = answer.outcome else {
            panic!("expected found");
        };
        assert!(
            results[0].exactness.is_approximate(),
            "a hash match alone does not certify reconstructibility"
        );
    }

    // _(Dependents order selector: the recovery re-run reproduces the selected order)_ — the
    // recipe's re-run line carries the order the caller chose, so following an unranked answer's
    // recipe cannot silently come back under the ranked default; the ranked default is carried
    // explicitly too.
    #[test]
    fn recipe_rerun_carries_the_selected_order() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        for (order, flag) in [
            (OrderMode::Unranked, "--order unranked"),
            (OrderMode::Ranked, "--order ranked"),
        ] {
            let req = ImpactRequest {
                order,
                ..request(&changes, &pre_contents, "different", "h")
            };
            let recipe = recovery_recipe(&req);
            let rerun = recipe
                .steps
                .iter()
                .find(|s| s.contains("c10r impact"))
                .expect("the recipe carries a re-run step");
            assert!(rerun.contains(flag), "the re-run reproduces the order: {rerun}");
        }
    }

    // The recipe carries the substituted base revision and workspace identity, builds into and
    // re-queries a throwaway index rather than the queried one, includes the untracked-copy step
    // exactly when untracked sources are present, and shell-quotes a path containing a space.
    #[test]
    fn recipe_substitutes_values_and_quotes_a_space() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        let untracked = vec!["has space/file.rs".to_string()];
        let req = ImpactRequest {
            mode: &SeedMode::WorkingTree,
            paths: &[PathBuf::from("has space/file.rs")],
            base_revision: "0123456789abcdef",
            changes: &changes,
            pre_contents: &pre_contents,
            post_contents: &pre_contents,
            language: Language::Rust,
            pre_change_hash: "different",
            index_hash: "h",
            db: "path with space/index.db",
            workspace: "ws name",
            prefix: "",
            reconstructible: true,
            untracked_sources: &untracked,
            range_head: None,
            depth: 2,
            order: OrderMode::Unranked,
        };
        let recipe = recovery_recipe(&req);
        assert_eq!(recipe.base_revision, "0123456789abcdef");
        assert_eq!(recipe.workspace, "ws name");
        // The throwaway paths are named through a shell variable, so the base-revision derivation
        // lives in the step that sets it rather than in the path text itself.
        assert!(
            recipe.steps[0].contains("c10r-exact-01234567") && recipe.steps[0].contains("TMPDIR"),
            "the throwaway path is derived from the base revision and honors TMPDIR: {recipe:?}"
        );
        assert_ne!(
            recipe.db, "path with space/index.db",
            "the recipe never names the queried index path: {recipe:?}"
        );
    }

    // The re-run line appends ` -- <paths>` (each shell-quoted) exactly when paths were given.
    #[test]
    fn recipe_rerun_appends_paths_exactly_when_given() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        let rerun_for = |paths: &[PathBuf]| {
            let req = ImpactRequest {
                paths,
                ..request(&changes, &pre_contents, "different", "h")
            };
            recovery_recipe(&req)
                .steps
                .into_iter()
                .find(|s| s.starts_with("c10r impact"))
                .expect("the recipe carries a re-run step")
        };

        let with_paths = rerun_for(&[PathBuf::from("src/a.rs"), PathBuf::from("has space/b.rs")]);
        assert!(
            with_paths.ends_with(" -- 'src/a.rs' 'has space/b.rs'"),
            "the given paths follow `--`: {with_paths}"
        );
        let without_paths = rerun_for(&[]);
        assert!(!without_paths.contains(" -- "), "no paths, no `--`: {without_paths}");
    }

    // The recipe never names the queried index in its build step, and its cleanup removes the
    // throwaway index it created itself — following the recipe must never leave the caller's live
    // index replaced with a historical one.
    #[test]
    fn recipe_never_builds_into_the_queried_index_and_cleans_up_its_own() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        let req = ImpactRequest {
            mode: &SeedMode::WorkingTree,
            paths: &[],
            base_revision: "0123456789abcdef",
            changes: &changes,
            pre_contents: &pre_contents,
            post_contents: &pre_contents,
            language: Language::Rust,
            pre_change_hash: "different",
            index_hash: "h",
            db: ".c10r/index.db",
            workspace: "ws",
            prefix: "",
            reconstructible: true,
            untracked_sources: &[],
            range_head: None,
            depth: 1,
            order: OrderMode::Unranked,
        };
        let recipe = recovery_recipe(&req);
        let build_step = recipe
            .steps
            .iter()
            .find(|s| s.starts_with("c10r build"))
            .expect("a build step");
        assert!(
            !build_step.contains(".c10r/index.db"),
            "the build step must not name the queried index: {build_step}"
        );
        assert!(
            recipe
                .steps
                .iter()
                .any(|s| s.starts_with("rm -f") && s.contains(&recipe.db)),
            "cleanup removes the throwaway index the recipe created: {:?}",
            recipe.steps
        );
    }

    // The build step targets the workspace's prefix inside the throwaway worktree, not the
    // repository root, when the workspace sits below the repository root.
    #[test]
    fn build_step_targets_the_workspace_prefix_inside_the_worktree() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        let req = ImpactRequest {
            mode: &SeedMode::WorkingTree,
            paths: &[],
            base_revision: "0123456789abcdef",
            changes: &changes,
            pre_contents: &pre_contents,
            post_contents: &pre_contents,
            language: Language::Rust,
            pre_change_hash: "different",
            index_hash: "h",
            db: "index.db",
            workspace: "ws",
            prefix: "sub/dir/",
            reconstructible: true,
            untracked_sources: &[],
            range_head: None,
            depth: 1,
            order: OrderMode::Unranked,
        };
        let recipe = recovery_recipe(&req);
        let build_step = recipe
            .steps
            .iter()
            .find(|s| s.starts_with("c10r build"))
            .expect("a build step");
        assert!(
            build_step.contains("sub/dir/'"),
            "the build target carries the workspace prefix, trailing slash unstripped: {build_step}"
        );
    }

    // A range recipe's re-run enters the workspace's own directory inside the head worktree, not the
    // head worktree's root. The build step already targets the workspace subtree inside the base
    // worktree, so a re-run from the repository root would discover a different source set than the
    // index was built over — the hash could never match and the procedure would never converge, which
    // is precisely the exactness the recipe promises.
    #[test]
    fn range_rerun_enters_the_workspace_prefix_inside_the_head_worktree() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        let req = ImpactRequest {
            mode: &SeedMode::Revspec("aaaa..bbbb".to_string()),
            paths: &[],
            base_revision: "0123456789abcdef",
            changes: &changes,
            pre_contents: &pre_contents,
            post_contents: &pre_contents,
            language: Language::Rust,
            pre_change_hash: "different",
            index_hash: "h",
            db: "index.db",
            workspace: "ws",
            prefix: "sub/dir/",
            reconstructible: false,
            untracked_sources: &[],
            range_head: Some("fedcba9876543210"),
            depth: 1,
            order: OrderMode::Unranked,
        };
        let recipe = recovery_recipe(&req);
        let rerun = recipe
            .steps
            .iter()
            .find(|s| s.contains("c10r impact"))
            .expect("a re-run step");
        assert!(
            rerun.contains("\"$C10R_TMP_HEAD\"'/sub/dir/'"),
            "the range re-run enters the workspace prefix inside the head worktree: {rerun}"
        );

        // The same recipe with the workspace at the repository root enters the worktree itself, with
        // no stray prefix word — the prefix is appended only when there is one.
        let root_req = ImpactRequest { prefix: "", ..req };
        let root_recipe = recovery_recipe(&root_req);
        let root_rerun = root_recipe
            .steps
            .iter()
            .find(|s| s.contains("c10r impact"))
            .expect("a re-run step");
        assert!(
            root_rerun.contains("( cd \"$C10R_TMP_HEAD\" &&"),
            "a root workspace's re-run enters the head worktree itself: {root_rerun}"
        );
    }

    // The copy step is emitted exactly when the untracked list is non-empty, shell-quotes a name
    // containing a space, and guards both `dirname` and `cp` with `--` so an option-looking name
    // cannot break the command it is spliced into.
    #[test]
    fn copy_step_is_emitted_exactly_for_a_nonempty_untracked_list_and_guards_with_double_dash() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        let untracked = vec!["has space/file.rs".to_string()];
        let req_with = ImpactRequest {
            mode: &SeedMode::WorkingTree,
            paths: &[],
            base_revision: "0123456789abcdef",
            changes: &changes,
            pre_contents: &pre_contents,
            post_contents: &pre_contents,
            language: Language::Rust,
            pre_change_hash: "different",
            index_hash: "h",
            db: "index.db",
            workspace: "ws",
            prefix: "",
            reconstructible: true,
            untracked_sources: &untracked,
            range_head: None,
            depth: 1,
            order: OrderMode::Unranked,
        };
        let recipe = recovery_recipe(&req_with);
        let copy_step = recipe
            .steps
            .iter()
            .find(|s| s.starts_with("for f in"))
            .expect("a copy step when untracked sources exist");
        assert!(copy_step.contains("'has space/file.rs'"), "{copy_step}");
        assert!(copy_step.contains("dirname -- "), "{copy_step}");
        assert!(copy_step.contains("cp -- "), "{copy_step}");

        let req_without = ImpactRequest {
            untracked_sources: &[],
            ..ImpactRequest {
                mode: &SeedMode::WorkingTree,
                paths: &[],
                base_revision: "0123456789abcdef",
                changes: &changes,
                pre_contents: &pre_contents,
                post_contents: &pre_contents,
                language: Language::Rust,
                pre_change_hash: "different",
                index_hash: "h",
                db: "index.db",
                workspace: "ws",
                prefix: "",
                reconstructible: true,
                untracked_sources: &untracked,
                range_head: None,
                depth: 1,
                order: OrderMode::Unranked,
            }
        };
        let recipe = recovery_recipe(&req_without);
        assert!(!recipe.steps.iter().any(|s| s.starts_with("for f in")));
    }

    // A range answer's recipe carries a second, head-side worktree and re-runs the query in a
    // subshell `cd`'d to it; a working-tree answer's recipe carries neither, and skips the
    // untracked-copy step for a range even when untracked sources exist (they belong to neither
    // commit the range straddles).
    #[test]
    fn range_recipe_carries_a_head_worktree_and_a_subshell_rerun() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        let untracked = vec!["scratch.rs".to_string()];
        let mode = SeedMode::Revspec("main..HEAD".to_string());
        let range_req = ImpactRequest {
            mode: &mode,
            paths: &[],
            base_revision: "0123456789abcdef",
            changes: &changes,
            pre_contents: &pre_contents,
            post_contents: &pre_contents,
            language: Language::Rust,
            pre_change_hash: "different",
            index_hash: "h",
            db: "index.db",
            workspace: "ws",
            prefix: "",
            reconstructible: false,
            untracked_sources: &untracked,
            range_head: Some("fedcba9876543210"),
            depth: 1,
            order: OrderMode::Unranked,
        };
        let recipe = recovery_recipe(&range_req);
        assert_eq!(
            recipe
                .steps
                .iter()
                .filter(|s| s.starts_with("git worktree add"))
                .count(),
            2,
            "a range recipe adds a worktree at the base and one at the head: {:?}",
            recipe.steps
        );
        assert!(
            recipe
                .steps
                .iter()
                .any(|s| s.starts_with("( cd ") && s.contains("c10r impact")),
            "the re-run happens in a subshell cd'd to the head worktree: {:?}",
            recipe.steps
        );
        assert!(
            !recipe.steps.iter().any(|s| s.starts_with("for f in")),
            "untracked files belong to neither commit a range straddles, so no copy step: {:?}",
            recipe.steps
        );

        let wt_req = ImpactRequest {
            range_head: None,
            ..ImpactRequest {
                mode: &SeedMode::WorkingTree,
                paths: &[],
                base_revision: "0123456789abcdef",
                changes: &changes,
                pre_contents: &pre_contents,
                post_contents: &pre_contents,
                language: Language::Rust,
                pre_change_hash: "different",
                index_hash: "h",
                db: "index.db",
                workspace: "ws",
                prefix: "",
                reconstructible: false,
                untracked_sources: &[],
                range_head: Some("unused"),
                depth: 1,
                order: OrderMode::Unranked,
            }
        };
        let recipe = recovery_recipe(&wt_req);
        assert_eq!(
            recipe
                .steps
                .iter()
                .filter(|s| s.starts_with("git worktree add"))
                .count(),
            1,
            "a working-tree recipe adds only the base worktree: {:?}",
            recipe.steps
        );
        assert!(!recipe.steps.iter().any(|s| s.starts_with("( cd ")));
    }

    // _(An approximate answer carries a runnable recovery recipe)_ — "runnable" is checked, not
    // assumed: the emitted block parses as a shell script under `sh -n`, so the quoting that splices
    // a spaced path, a spaced workspace identity, and the untracked-copy loop into command lines
    // cannot silently produce something a caller could not paste and run. `sh -n` parses without
    // executing, so nothing in the recipe runs here.
    #[test]
    fn recipe_parses_as_a_shell_script() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        let untracked = vec!["has space/file.rs".to_string(), "it's/quoted.rs".to_string()];
        let req = ImpactRequest {
            mode: &SeedMode::Staged,
            paths: &[PathBuf::from("has space/file.rs"), PathBuf::from("it's/quoted.rs")],
            base_revision: "0123456789abcdef",
            changes: &changes,
            pre_contents: &pre_contents,
            post_contents: &pre_contents,
            language: Language::Rust,
            pre_change_hash: "different",
            index_hash: "h",
            db: "path with space/index.db",
            workspace: "ws 'name'",
            prefix: "sub/",
            reconstructible: false,
            untracked_sources: &untracked,
            range_head: None,
            depth: 2,
            order: OrderMode::Unranked,
        };
        let script = recovery_recipe(&req).steps.join("\n");

        let status = std::process::Command::new("sh")
            .arg("-n")
            .arg("-c")
            .arg(&script)
            .status()
            .expect("sh runs");
        assert!(status.success(), "the emitted recipe is not valid shell:\n{script}");
    }

    // The range shape — a second, head-side worktree plus a subshelled re-run — also parses as valid
    // shell.
    #[test]
    fn range_recipe_parses_as_a_shell_script() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        let mode = SeedMode::Revspec("main...HEAD".to_string());
        let req = ImpactRequest {
            mode: &mode,
            paths: &[PathBuf::from("has space/file.rs")],
            base_revision: "0123456789abcdef",
            changes: &changes,
            pre_contents: &pre_contents,
            post_contents: &pre_contents,
            language: Language::Rust,
            pre_change_hash: "different",
            index_hash: "h",
            db: "index.db",
            workspace: "ws",
            prefix: "",
            reconstructible: false,
            untracked_sources: &[],
            range_head: Some("fedcba9876543210"),
            depth: 1,
            order: OrderMode::Unranked,
        };
        let script = recovery_recipe(&req).steps.join("\n");

        let status = std::process::Command::new("sh")
            .arg("-n")
            .arg("-c")
            .arg(&script)
            .status()
            .expect("sh runs");
        assert!(status.success(), "the range recipe is not valid shell:\n{script}");
    }

    // The exactness grade alone: an exact answer is not approximate, one carrying a recovery recipe is.
    #[test]
    fn only_an_approximate_exactness_is_approximate() {
        let changes: Vec<FileChange> = vec![];
        let pre_contents = BTreeMap::new();
        let recovery = recovery_recipe(&request(&changes, &pre_contents, "different", "h"));
        assert!(!Exactness::Exact.is_approximate());
        assert!(Exactness::Approximate { recovery }.is_approximate());
    }

    /// A row with the given kind, span, and header end (`None` for a document's own module).
    fn row(id: &str, kind: &str, span: (usize, usize), header_end: Option<usize>) -> SymbolRow {
        let mut row = plain_row(id, "doc", span.0, span.1);
        row.kind = kind.to_string();
        row.header_end = header_end.map(|offset| (offset, LineColumn { line: 1, column: 1 }));
        row
    }

    /// The ids `removal_seeds` selects for `rows` and `range`, sorted, with `forms` giving each member's
    /// attribute-end offset.
    fn selected(rows: Vec<SymbolRow>, range: (usize, usize), forms: &[(&str, usize)]) -> Vec<String> {
        let mut ids: Vec<String> = removal_seeds(rows, range, &mut |row| {
            forms
                .iter()
                .find(|(id, _)| *id == row.canonical_id.as_str())
                .map(|(_, form_start)| *form_start)
        })
        .iter()
        .map(|r| r.canonical_id.as_str().to_string())
        .collect();
        ids.sort();
        ids
    }

    // A candidate inside the touched header of another is not a seed; the header's owner is.
    #[test]
    fn a_parameter_inside_a_touched_header_is_not_a_seed() {
        let rows = vec![
            row("fn", "function", (0, 100), Some(40)),
            row("param", "variable", (10, 20), Some(20)),
        ];
        assert_eq!(selected(rows, (12, 15), &[]), vec!["fn"]);
    }

    // A range touching a header seeds its owner even though a member it encloses is also overlapped;
    // a range clear of the header seeds only the narrowest enclosing candidate.
    #[test]
    fn a_header_touch_or_the_narrowest_enclosure_decides_the_seeds() {
        let rows = || {
            vec![
                row("outer", "function", (0, 100), Some(40)),
                row("inner", "function", (50, 80), Some(60)),
            ]
        };
        assert_eq!(selected(rows(), (10, 55), &[]), vec!["inner", "outer"]);
        assert_eq!(selected(rows(), (65, 70), &[]), vec!["inner"]);
    }

    // Same-span twins never eliminate each other.
    #[test]
    fn equal_spans_both_survive() {
        let rows = vec![
            row("twin#0", "constant", (0, 50), Some(50)),
            row("twin#1", "constant", (0, 50), Some(50)),
        ];
        assert_eq!(selected(rows, (10, 20), &[]), vec!["twin#0", "twin#1"]);
    }

    // A row with no header end is a document's own module, and is never a seed.
    #[test]
    fn a_row_without_a_header_end_is_never_a_seed() {
        let module = || row("module", "module", (0, 200), None);
        assert!(selected(vec![module()], (10, 20), &[]).is_empty());
        let rows = vec![module(), row("fn", "function", (0, 200), Some(30))];
        assert_eq!(selected(rows, (100, 110), &[]), vec!["fn"]);
    }

    // A change inside a field's attributes also seeds the enclosing type; a change after them does not.
    #[test]
    fn a_field_attribute_change_also_seeds_its_struct() {
        let rows = || {
            vec![
                row("struct", "type", (0, 200), Some(30)),
                row("field", "field", (100, 150), Some(150)),
            ]
        };
        let forms = [("field", 120)];
        assert_eq!(selected(rows(), (105, 110), &forms), vec!["field", "struct"]);
        assert_eq!(selected(rows(), (130, 140), &forms), vec!["field"]);
    }

    // The chain climbs through variants and stops at the first declaration that is not a variant or field.
    #[test]
    fn a_variant_field_attribute_change_seeds_up_to_the_enum() {
        let rows = vec![
            row("enum", "type", (0, 300), Some(20)),
            row("variant", "enum_member", (100, 200), Some(120)),
            row("field", "field", (150, 180), Some(180)),
        ];
        assert_eq!(
            selected(rows, (152, 155), &[("field", 160)]),
            vec!["enum", "field", "variant"]
        );
    }

    // A class-level variable also seeds its class; a module-level variable seeds only itself.
    #[test]
    fn a_class_level_variable_also_seeds_its_class() {
        let class_rows = vec![
            row("class", "type", (0, 200), Some(15)),
            row("variable", "variable", (50, 100), Some(100)),
        ];
        assert_eq!(selected(class_rows, (60, 70), &[]), vec!["class", "variable"]);
        let module_rows = vec![
            row("module", "module", (0, 400), None),
            row("variable", "variable", (50, 100), Some(100)),
        ];
        assert_eq!(selected(module_rows, (60, 70), &[]), vec!["variable"]);
    }

    // An insertion into the only declaration of a file seeds it, now that only the document's own
    // module is excluded.
    #[test]
    fn an_insertion_into_a_whole_file_declaration_seeds_it() {
        let text = "fn only() {\n    body\n}\n";
        let rows = vec![
            row("module", "module", (0, text.len()), None),
            row("only", "function", (0, text.len() - 1), Some(11)),
        ];
        let seeds = insertion_seeds(rows, (0, text.len() - 1), false);
        let ids: Vec<&str> = seeds.iter().map(|r| r.canonical_id.as_str()).collect();
        assert_eq!(ids, vec!["only"]);
    }

    // Inserted lines that are a field's attributes seed the struct too; any other insertion into the
    // field seeds only the field.
    #[test]
    fn inserted_attribute_lines_seed_the_field_and_its_struct() {
        let rows = || {
            vec![
                row("struct", "type", (0, 200), Some(30)),
                row("field", "field", (100, 150), Some(150)),
            ]
        };
        let ids = |in_attributes| -> Vec<String> {
            let mut ids: Vec<String> = insertion_seeds(rows(), (100, 150), in_attributes)
                .iter()
                .map(|r| r.canonical_id.as_str().to_string())
                .collect();
            ids.sort();
            ids
        };
        assert_eq!(ids(true), vec!["field", "struct"]);
        assert_eq!(ids(false), vec!["field"]);
    }

    /// A syntax declaration spanning `start..end`.
    fn declaration(start: usize, end: usize) -> SyntaxDeclaration {
        SyntaxDeclaration {
            node_kind: "function_item".to_string(),
            name_span: ByteSpan { start, end: start },
            full_span: ByteSpan { start, end },
            member: None,
        }
    }

    // The innermost declaration containing the inserted text is chosen, except one the insertion adds
    // whole, which the declaration enclosing it replaces.
    #[test]
    fn the_innermost_declaration_not_wholly_inserted_is_chosen() {
        let inserted = InsertedText {
            lines: (40, 60),
            content: (44, 58),
        };
        let spans = |list: &[(usize, usize)]| -> Vec<SyntaxDeclaration> {
            list.iter().map(|&(start, end)| declaration(start, end)).collect()
        };
        let chosen = |list: &[(usize, usize)]| {
            innermost_declaration(&spans(list), &inserted).map(|d| (d.full_span.start, d.full_span.end))
        };
        // The narrower of two enclosing declarations.
        assert_eq!(chosen(&[(0, 200), (30, 100)]), Some((30, 100)));
        // A declaration the inserted lines make whole is skipped; its enclosure is used.
        assert_eq!(chosen(&[(0, 200), (44, 58)]), Some((0, 200)));
        // A declaration that extends past the inserted lines on one side is not wholly inside them.
        assert_eq!(chosen(&[(0, 200), (44, 90)]), Some((44, 90)));
        // Declarations beside or short of the inserted text do not contain it.
        assert_eq!(chosen(&[(0, 40), (60, 90), (44, 50)]), None);
        assert_eq!(chosen(&[]), None);
    }

    // Offsets map from the post-change text back across every hunk of the file: a byte after a hunk
    // moves back by what the hunks before it added, and one inside inserted text maps to the point the
    // text was inserted at.
    #[test]
    fn post_change_offsets_map_back_across_the_hunks() {
        let pre = "a\nb\nc\nd\n";
        let post = "a\nX\nY\nb\nc\nZ\nd\n";
        let change = FileChange {
            kind: ChangeKind::Modified,
            pre_path: Some("doc.rs".to_string()),
            post_path: Some("doc.rs".to_string()),
            pre_ranges: vec![LineRange { start: 1, count: 0 }, LineRange { start: 3, count: 0 }],
            post_ranges: vec![LineRange { start: 2, count: 2 }, LineRange { start: 6, count: 1 }],
        };
        let map = HunkMap::new(&change, &LineIndex::new(pre), &LineIndex::new(post));
        // (post-change offset, toward the end, pre-change offset)
        let cases = [
            (0, false, 0),
            (2, false, 2),
            (4, false, 2),
            (4, true, 2),
            (6, false, 2),
            (8, true, 4),
            (10, false, 6),
            (11, true, 6),
            (12, false, 6),
        ];
        for (offset, toward_end, expected) in cases {
            assert_eq!(map.to_pre_change(offset, toward_end), expected, "offset {offset}");
        }
    }

    // A declaration's pre-change part drops the inserted text and the whitespace bordering the point
    // it was inserted at; nothing is left when only whitespace remains.
    #[test]
    fn the_pre_change_part_skips_whitespace_at_the_insertion_point() {
        let pre = "fn f() {\n    a();\n}\n";
        let post = "fn f() {\n    a();\n    b();\n}\n";
        let change = FileChange {
            kind: ChangeKind::Modified,
            pre_path: Some("doc.rs".to_string()),
            post_path: Some("doc.rs".to_string()),
            pre_ranges: vec![LineRange { start: 2, count: 0 }],
            post_ranges: vec![LineRange { start: 3, count: 1 }],
        };
        let map = HunkMap::new(&change, &LineIndex::new(pre), &LineIndex::new(post));
        let span = |start, end| ByteSpan { start, end };
        let whole = post.len() - 1;
        assert_eq!(pre_change_part(&map, span(0, whole), pre), Some((0, pre.len() - 1)));
        // A declaration that begins in the inserted lines keeps the bytes after them.
        let inserted_start = post.find("    b();").unwrap();
        assert_eq!(
            pre_change_part(&map, span(inserted_start + 4, whole), pre),
            Some((pre.find('}').unwrap(), pre.len() - 1))
        );
        // One that lies inside the inserted lines has nothing left.
        assert_eq!(
            pre_change_part(&map, span(inserted_start + 4, inserted_start + 9), pre),
            None
        );
    }
}
