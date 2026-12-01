//! The syntax oracle: tree-sitter structure and enclosure over a source file, for every language
//! the join consumes.
//!
//! This oracle is always fresh, error-tolerant, and needs no build. It owns structure and
//! enclosure; the semantic index owns cross-file identity. The join reconciles the two.
//!
//! The oracle exposes exactly what the join needs: the identifier (name) node whose span contains a
//! given byte span, and the chain of persisted declarations that enclose a byte offset (a closure is
//! not a persisted declaration, so it is transparent to the chain — a reference inside a closure
//! attributes to the enclosing function).
//!
//! Structure differs by language, so declaration kinds, name-node kinds, and the module-declaration
//! query are each a per-[`Language`] table; the query surface itself ([`SyntaxTree`]'s methods) is
//! the same for every language a caller selects.

use tree_sitter::{Node, Parser, Tree};

use super::range::ByteSpan;

#[cfg(test)]
thread_local! {
    /// Documents parsed on this thread: the syntax-work evidence the in-crate work-bound tests
    /// read. Thread-local because ingest is single-threaded, so a thread-scoped count is exact
    /// regardless of other tests running in parallel in the same binary.
    static PARSE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Reset this thread's parse counter.
#[cfg(test)]
pub fn reset_parse_count() {
    PARSE_COUNT.with(|count| count.set(0));
}

/// The number of [`SyntaxTree::parse`] calls on this thread since the last reset.
#[cfg(test)]
pub fn parse_count() -> usize {
    PARSE_COUNT.with(|count| count.get())
}

/// The source language a [`SyntaxTree`] is parsed as, selecting its declaration-kind and name-node
/// tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    Python,
}

/// A parsed syntax tree over one source file, retaining the source for byte slicing.
pub struct SyntaxTree {
    tree: Tree,
    source: String,
    language: Language,
}

/// A declaration node the graph persists, identified by the byte span of its name and its full
/// span. The name span is what a semantic occurrence at the declaration site matches against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxDeclaration {
    /// The declaration's kind, as the tree-sitter node kind (e.g. `function_item`, `struct_item`).
    pub node_kind: String,
    /// The byte span of the declaration's name identifier.
    pub name_span: ByteSpan,
    /// The byte span of the whole declaration (its full source body).
    pub full_span: ByteSpan,
    /// What kind of member the declaration is; `None` for every other declaration.
    pub member: Option<MemberKind>,
}

/// A declaration that is a member of an enclosing construct rather than a standalone item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    /// A Rust named struct or union field.
    Field,
    /// A Rust enum variant.
    Variant,
    /// A Python variable assigned at class scope.
    ClassVariable,
    /// A Python variable assigned at module scope.
    ModuleVariable,
}

/// A declaration's tier content: its signature (declaration form without a body) and its interface
/// (the signature together with its own documentation).
///
/// Total by construction: [`SyntaxTree::declaration_tiers`] never fails to produce one, degrading to
/// coarser content for shapes it does not specifically recognize rather than erroring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclarationTiers {
    /// The declaration form without its body: a header cut at its body delimiter, or the full
    /// declaration text when the declaration has no body distinct from its form.
    pub signature: String,
    /// The signature together with the declaration's own documentation, in source order. Equal to
    /// the signature when the declaration carries no documentation of its own.
    pub interface: String,
    /// The byte offset where the declaration form ends: the body delimiter, or the end of the
    /// declaration's span when it has no distinct body. Lies within the declaration's span.
    pub header_end: usize,
}

/// The class of one spelled token: what a clone-equivalence normalization may substitute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenClass {
    /// A name token a consistent renaming may substitute.
    Identifier,
    /// A literal value a consistent substitution may replace.
    Literal,
    /// Structure: keywords, punctuation, operators — never substituted.
    Other,
    /// One contained corpus symbol in a comparable token sequence, never spelled by
    /// [`SyntaxTree::spelled_tokens`]. Its text is the contained symbol's canonical identity and its
    /// start is the contained span's start; it never matches any token.
    Boundary,
}

/// One token of a declaration's spelled sequence, comments and whitespace excluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpelledToken {
    /// The token's substitution class.
    pub class: TokenClass,
    /// The token text as spelled in the source.
    pub text: String,
    /// The token's starting byte offset, fixing source order.
    pub start: usize,
    /// Whether the token is a data token: a literal, a sign directly before a numeric literal, a
    /// punctuation token, or part of a record literal's structure as the language's backend
    /// classifies it. A boundary is never data.
    pub data: bool,
}

/// The name-token spans of the trait, the implementing type, and the functions in one
/// `impl Trait for Type` block.
///
/// Each span points at the terminal identifier token — the identifier inside a generic type
/// (`From<DetailArg>` → `From`), the terminal segment of a qualified path (`fmt::Display` →
/// `Display`), the bare identifier otherwise — so edge derivation can resolve it through the aligned
/// occurrence sitting at exactly that location, never by matching display names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraitImpl {
    /// The name-token span of the implementing type; `None` when the self type carries no name
    /// token (a reference, a tuple, a slice).
    pub type_name_span: Option<ByteSpan>,
    /// The name-token span of the implemented trait.
    pub trait_name_span: ByteSpan,
    /// The name-token spans of the functions declared directly in the impl body, in source order.
    pub function_name_spans: Vec<ByteSpan>,
}

/// The subclass/base name-token spans of one Python `class Sub(Base1, Base2):` definition.
///
/// Each base span points at the terminal identifier token (a dotted base `module.Base` → `Base`;
/// the bare identifier otherwise), so `type_hierarchy` edge derivation resolves it through the
/// aligned occurrence sitting at exactly that location — the Python analog of [`TraitImpl`]. A base
/// shape carrying no resolvable name token (a call, a subscript) contributes no span: skip, never
/// guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassBases {
    /// The name-token span of the class being defined.
    pub class_name_span: ByteSpan,
    /// The name-token spans of the declared bases, in declaration order.
    pub base_name_spans: Vec<ByteSpan>,
    /// The names bound directly in the class body, in source order.
    pub bindings: Vec<ClassBinding>,
}

/// Whether a name bound in a Python class body is a function definition or any other binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassBindingKind {
    /// A `def`, decorated or not.
    Function,
    /// An assignment (annotated only when it has a value), a nested class, or an import.
    Other,
}

/// One name bound directly in a Python class body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassBinding {
    /// The bound name's text.
    pub name: String,
    /// The name-token span of the bound name.
    pub name_span: ByteSpan,
    /// Whether the name is bound by a function definition or by something else.
    pub kind: ClassBindingKind,
}

/// One call expression whose callee names a function or method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    /// The byte span of the called name.
    pub name_span: ByteSpan,
    /// The called name's text.
    pub name: String,
    /// The byte span of the receiver expression or path, when the callee has one.
    pub receiver_span: Option<ByteSpan>,
}

/// One declared alias binding: a document-local name bound to a target token, from an
/// `import ... as ...`-shaped construct.
///
/// The join verifies a binding by checking whether an aligned occurrence already sits at
/// `target_token_span` (or at the whole `binding_span`, the shape scip-python emits at from-import
/// binding sites) — the binding is only usable evidence once that occurrence's symbol identity is
/// known, never by comparing names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AliasBinding {
    /// The byte span of the alias identifier — the local name a reference token must spell to use
    /// this binding.
    pub alias_name_span: ByteSpan,
    /// The byte span of the target token the alias binds to: the aliased name's own span (Python) or
    /// the terminal path segment being renamed (Rust).
    pub target_token_span: ByteSpan,
    /// The byte span of the whole binding construct — the `aliased_import` (Python) or
    /// `use_as_clause` (Rust) node, covering `target as alias`.
    pub binding_span: ByteSpan,
}

/// One Python relative import statement: `from <dots><module> import <names>`.
///
/// `module` holds the dotted components after the dots (empty for `from . import x`), and `names` the
/// imported names with aliases dropped (a wildcard import has none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelativeImport {
    /// The byte span of the whole statement.
    pub span: ByteSpan,
    /// The number of leading dots.
    pub dots: usize,
    /// The components of the module path after the dots.
    pub module: Vec<String>,
    /// The imported names, in source order.
    pub names: Vec<String>,
}

/// The syntactic construct located at a byte span: its node kind, full span, and — for
/// operator-shaped expressions — the operator token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstructAt {
    /// The tree-sitter node kind (e.g. `binary_expression`, `try_expression`, `crate`).
    pub kind: String,
    /// The construct's full byte span.
    pub span: ByteSpan,
    /// The operator token for binary / compound-assignment / unary expressions, else `None`.
    pub operator: Option<String>,
}

/// A Rust module gated to the test configuration (`#[cfg(test)]`): its name-token span, and its
/// whole item span when its body is inline (`None` for an out-of-line `mod name;` declaration whose
/// body lives in its own document).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CfgTestModule {
    /// The byte span of the module's name identifier.
    pub name_span: ByteSpan,
    /// The whole `mod` item's span when the body is inline; `None` for `mod name;`.
    pub inline_span: Option<ByteSpan>,
}

/// What an out-of-line `mod name;` declaration says about the file that holds its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleFileRequest {
    /// The declared module name.
    pub name: String,
    /// The names of the inline modules enclosing the declaration, outermost first.
    pub inline_parents: Vec<String>,
    /// The value of the declaration's `#[path = "..."]` attribute, when it has one.
    pub path_attribute: Option<String>,
}

/// The shape of a Rust range construct (`range_expression` or `range_pattern`) at its operator
/// token: which ends are present, and whether the operator is inclusive.
///
/// The six Rust range forms reduce to these two axes rather than being named after their `std::ops`
/// types (`Range`, `RangeFrom`, `RangeTo`, `RangeFull`, `RangeInclusive`, `RangeToInclusive`) — the
/// axes are what the syntax layer can read off the operator token and its neighbors without
/// consulting type information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeShape {
    /// Whether a start operand precedes the operator (`a..`, `a..b`, `a..=b`).
    pub has_start: bool,
    /// Whether an end operand follows the operator (`..b`, `a..b`, `..=b`, `a..=b`).
    pub has_end: bool,
    /// Whether the operator is the inclusive form `..=` rather than `..`.
    pub inclusive: bool,
}

/// tree-sitter node kinds that correspond to persisted Rust declarations.
const RUST_DECLARATION_KINDS: &[&str] = &[
    "mod_item",
    "struct_item",
    "enum_item",
    "union_item",
    "trait_item",
    "impl_item",
    "function_item",
    "const_item",
    "static_item",
    "type_item",
    "function_signature_item",
    "field_declaration",
    "enum_variant",
];

/// tree-sitter node kinds that correspond to persisted Python declarations: the module (the whole
/// document), classes, functions (async functions are `function_definition` nodes too, so they
/// need no separate entry), and the statements that assign a module or class variable.
const PYTHON_DECLARATION_KINDS: &[&str] = &[
    "module",
    "class_definition",
    "function_definition",
    "expression_statement",
];

/// The persisted-declaration node kinds for `language`.
fn declaration_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => RUST_DECLARATION_KINDS,
        Language::Python => PYTHON_DECLARATION_KINDS,
    }
}

/// The identifier-like (name) node kinds for `language`.
fn name_node_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => &[
            "identifier",
            "type_identifier",
            "field_identifier",
            "shorthand_field_identifier",
        ],
        Language::Python => &["identifier"],
    }
}

/// The called-name node and optional receiver node of a call's `function` field, or `None` when the
/// callee is not a shape that names a function.
fn callee_name(callee: Node, language: Language) -> Option<(Node, Option<Node>)> {
    match (language, callee.kind()) {
        (_, "identifier") => Some((callee, None)),
        (Language::Python, "attribute") => Some((
            callee.child_by_field_name("attribute")?,
            callee.child_by_field_name("object"),
        )),
        (Language::Rust, "field_expression") => Some((
            callee.child_by_field_name("field")?,
            callee.child_by_field_name("value"),
        )),
        (Language::Rust, "scoped_identifier") => {
            Some((callee.child_by_field_name("name")?, callee.child_by_field_name("path")))
        }
        (Language::Rust, "generic_function") => callee_name(callee.child_by_field_name("function")?, language),
        _ => None,
    }
}

fn span_of(node: Node) -> ByteSpan {
    ByteSpan {
        start: node.start_byte(),
        end: node.end_byte(),
    }
}

impl SyntaxTree {
    /// Parse `source` as `language`. Returns `None` only if the parser cannot be initialized.
    pub fn parse(source: &str, language: Language) -> Option<Self> {
        #[cfg(test)]
        PARSE_COUNT.with(|count| count.set(count.get() + 1));
        let mut parser = Parser::new();
        let grammar = match language {
            Language::Rust => tree_sitter_rust::LANGUAGE.into(),
            Language::Python => tree_sitter_python::LANGUAGE.into(),
        };
        parser.set_language(&grammar).ok()?;
        let tree = parser.parse(source, None)?;
        Some(Self {
            tree,
            source: source.to_string(),
            language,
        })
    }

    /// The source text this tree was parsed from.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The bytes at a span, or `None` if the span is out of bounds.
    pub fn text_at(&self, span: ByteSpan) -> Option<&str> {
        self.source.get(span.start..span.end)
    }

    /// Where the Rust field or enum variant persisted with `span` starts its own declaration form:
    /// the end of the attributes that open the span, equal to `span.start` when it has none.
    /// `None` when no field or variant has that span.
    pub fn rust_member_form_start(&self, span: ByteSpan) -> Option<usize> {
        let mut node = self
            .tree
            .root_node()
            .descendant_for_byte_range(span.end.checked_sub(1)?, span.end)?;
        loop {
            if matches!(node.kind(), "field_declaration" | "enum_variant")
                && node.end_byte() == span.end
                && rust_declaration_start(node) == span.start
            {
                // The indentation before the form is on the form's own line, not in the attributes.
                let attributes = self.source.get(span.start..node.start_byte())?;
                return Some(span.start + attributes.trim_end().len());
            }
            node = node.parent()?;
        }
    }

    /// Whether the parse holds an error or missing node that touches `span`.
    pub fn has_error_within(&self, span: ByteSpan) -> bool {
        let mut cursor = self.tree.walk();
        let mut stack = vec![self.tree.root_node()];
        while let Some(node) = stack.pop() {
            if !node.has_error() || node.start_byte() >= span.end || span.start > node.end_byte() {
                continue;
            }
            if node.is_error() || node.is_missing() {
                return true;
            }
            stack.extend(node.children(&mut cursor));
        }
        false
    }

    /// The smallest identifier (name) node whose span contains `span`.
    ///
    /// Returns the node's byte span. A semantic occurrence range covers a name token, so containment
    /// to an identifier node is the join's structural match; the caller then applies the
    /// text-equality guard.
    pub fn name_node_containing(&self, span: ByteSpan) -> Option<ByteSpan> {
        let root = self.tree.root_node();
        let mut best: Option<ByteSpan> = None;
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            let node_span = span_of(node);
            if !node_span.contains(&span) {
                continue;
            }
            if is_name_node(node, self.language) {
                // Prefer the tightest containing identifier.
                best = Some(match best {
                    Some(b) if (b.end - b.start) <= (node_span.end - node_span.start) => b,
                    _ => node_span,
                });
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        best
    }

    /// Whether any syntactic construct exists at `span` at all (identifier or otherwise).
    ///
    /// Used to distinguish the "semantic occurrence with no syntax at its location" outcome (macro
    /// expansion, coordinate drift) from a genuine text mismatch.
    pub fn has_construct_at(&self, span: ByteSpan) -> bool {
        let root = self.tree.root_node();
        root.descendant_for_byte_range(span.start, span.end.max(span.start + 1).min(root.end_byte()))
            .is_some()
    }

    /// The byte spans of the named direct children of the smallest named node that covers `span`,
    /// in source order, restricted to children lying wholly inside `span`.
    ///
    /// Empty when the covering node has no such children — the signal that the span offers no
    /// syntax boundary within it. The chunk splitter descends through this accessor instead of
    /// parsing, so splitting never re-parses a document the build already holds.
    pub fn child_spans_within(&self, span: ByteSpan) -> Vec<ByteSpan> {
        let root = self.tree.root_node();
        let end = span.end.clamp(span.start, root.end_byte());
        let Some(node) = root.named_descendant_for_byte_range(span.start, end) else {
            return Vec::new();
        };
        let mut cursor = node.walk();
        node.named_children(&mut cursor)
            .map(span_of)
            .filter(|child| span.contains(child))
            .collect()
    }

    /// The chain of persisted declarations enclosing `offset`, innermost first.
    ///
    /// Closures are not declaration kinds, so they never appear — a reference inside a closure
    /// resolves to the enclosing function. When the chain is empty, the enclosing construct is the
    /// module/file itself (the outermost attribution).
    pub fn enclosing_declarations(&self, offset: usize) -> Vec<SyntaxDeclaration> {
        let root = self.tree.root_node();
        let kinds = declaration_kinds(self.language);
        let mut chain = Vec::new();
        let mut node = root.descendant_for_byte_range(offset, offset);
        while let Some(n) = node {
            if let Some((target, name_span)) = attributed_declaration(n, kinds) {
                chain.push(declaration_of(target, name_span));
            }
            if kinds.contains(&n.kind())
                && let Some(name_span) = declaration_name_span(n)
            {
                chain.push(declaration_of(n, name_span));
            }
            node = n.parent();
        }
        chain
    }

    /// Whether `offset` lies within the attributes or decorators applied to a declaration, so the
    /// innermost entry of [`Self::enclosing_declarations`] is the declaration they apply to.
    pub fn within_attributes(&self, offset: usize) -> bool {
        let kinds = declaration_kinds(self.language);
        let mut node = self.tree.root_node().descendant_for_byte_range(offset, offset);
        while let Some(n) = node {
            if attributed_declaration(n, kinds).is_some() {
                return true;
            }
            node = n.parent();
        }
        false
    }

    /// Whether Python evaluates `offset` before it binds the name of the declaration whose name is at
    /// `name_span`: inside its decorators, or anywhere inside it when it is a variable assignment.
    /// The declaration's own name token is never such a position, and neither is any position of a
    /// Rust declaration.
    pub fn precedes_binding(&self, offset: usize, name_span: ByteSpan) -> bool {
        if self.language != Language::Python || (name_span.start <= offset && offset < name_span.end) {
            return false;
        }
        let Some(node) = self.declaration_node_at(name_span) else {
            return false;
        };
        let in_decorators = node
            .parent()
            .filter(|p| p.kind() == "decorated_definition")
            .is_some_and(|wrapper| wrapper.start_byte() <= offset && offset < node.start_byte());
        let in_assignment =
            node.kind() == "expression_statement" && node.start_byte() <= offset && offset < node.end_byte();
        in_decorators || in_assignment
    }

    /// Whether the declarations named at `a` and `b` are statements of one block: the same module
    /// body, class body, or compound-statement body. A decorated definition counts at its
    /// `decorated_definition` wrapper.
    pub fn same_statement_block(&self, a: ByteSpan, b: ByteSpan) -> bool {
        let block_of = |name_span| {
            let node = self.declaration_node_at(name_span)?;
            let statement = node
                .parent()
                .filter(|p| p.kind() == "decorated_definition")
                .unwrap_or(node);
            Some(statement.parent()?.id())
        };
        matches!((block_of(a), block_of(b)), (Some(x), Some(y)) if x == y)
    }

    /// The declaration node whose name token lies within `name_span`.
    fn declaration_node_at(&self, name_span: ByteSpan) -> Option<Node<'_>> {
        let kinds = declaration_kinds(self.language);
        let mut node = self
            .tree
            .root_node()
            .descendant_for_byte_range(name_span.start, name_span.end);
        while let Some(n) = node {
            if kinds.contains(&n.kind())
                && let Some(span) = declaration_name_span(n)
                && name_span.start <= span.start
                && span.end <= name_span.end
            {
                return Some(n);
            }
            node = n.parent();
        }
        None
    }

    /// The offset where the comments at the start of `span`, and the whitespace between them, end;
    /// `span.start` when the span does not open with a comment.
    pub fn skip_leading_comments(&self, span: ByteSpan) -> usize {
        let comments = comment_kinds(self.language);
        let mut start = span.start;
        loop {
            let rest = &self.source[start..span.end];
            let first = start + rest.len() - rest.trim_start().len();
            // Past the last comment, the next token's offset; unchanged when no comment opens the span.
            let settled = if start == span.start { start } else { first };
            let Some(mut node) = self.tree.root_node().descendant_for_byte_range(first, first) else {
                return settled;
            };
            while let Some(parent) = node.parent().filter(|p| comments.contains(&p.kind())) {
                node = parent;
            }
            if !comments.contains(&node.kind()) || node.start_byte() != first || node.end_byte() > span.end {
                return settled;
            }
            start = node.end_byte();
        }
    }

    /// The trait/type name-token spans for every `impl Trait for Type` block in the file.
    ///
    /// Each entry carries the terminal identifier span of the type and the trait (see [`TraitImpl`]),
    /// so `type_hierarchy` edge derivation resolves each span through the aligned occurrence at that
    /// location. A plain inherent `impl Type` (no trait) is skipped, as is any header whose trait has
    /// no resolvable name token. A self type with no name token (`&Widget`, a tuple) is still
    /// reported, with no type span. Functions declared directly in the body are listed; constants,
    /// types, macro invocations, and items nested inside function bodies are not.
    pub fn trait_impls(&self) -> Vec<TraitImpl> {
        let root = self.tree.root_node();
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == "impl_item"
                && let Some(trait_node) = node.child_by_field_name("trait")
                && let Some(type_node) = node.child_by_field_name("type")
                && let Some(trait_tok) = name_token(trait_node)
            {
                out.push(TraitImpl {
                    type_name_span: name_token(type_node).map(span_of),
                    trait_name_span: span_of(trait_tok),
                    function_name_spans: impl_function_name_spans(node),
                });
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// For every `impl` block in the file, the span of its self type (the span the block's
    /// declaration is anchored at) and that type's name-token span; `None` when the self type
    /// carries no name token (a reference, a tuple, a slice).
    pub fn impl_self_types(&self) -> Vec<(ByteSpan, Option<ByteSpan>)> {
        let root = self.tree.root_node();
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == "impl_item"
                && let Some(type_node) = node.child_by_field_name("type")
            {
                out.push((span_of(type_node), name_token(type_node).map(span_of)));
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// The subclass/base name-token spans for every `class Sub(Base1, Base2):` definition in a
    /// Python file — the Python analog of [`Self::trait_impls`].
    ///
    /// Each entry carries the class's own name-token span and one span per declared base's terminal
    /// identifier, so `type_hierarchy` edge derivation resolves each through the aligned occurrence
    /// at that location. A class without a superclass list contributes an entry with no base spans;
    /// keyword arguments in the header (`metaclass=...`) and base shapes without a name token are
    /// skipped, never guessed at.
    pub fn class_bases(&self) -> Vec<ClassBases> {
        let root = self.tree.root_node();
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == "class_definition"
                && let Some(name) = node.child_by_field_name("name")
            {
                let mut base_name_spans = Vec::new();
                if let Some(superclasses) = node.child_by_field_name("superclasses") {
                    let mut args_cursor = superclasses.walk();
                    for arg in superclasses.named_children(&mut args_cursor) {
                        if let Some(token) = python_base_name_token(arg) {
                            base_name_spans.push(span_of(token));
                        }
                    }
                }
                let mut bindings = Vec::new();
                if let Some(body) = node.child_by_field_name("body") {
                    collect_class_bindings(body, &self.source, &mut bindings);
                }
                out.push(ClassBases {
                    class_name_span: span_of(name),
                    base_name_spans,
                    bindings,
                });
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// Every call in the file, at any nesting depth, in no guaranteed order.
    ///
    /// The callee is the `function` field of a Python `call` or a Rust `call_expression`. Only a
    /// callee that is a plain name, an attribute / field access, or a path (looking through a
    /// turbofish) yields a call; any other callee, such as a subscript or a parenthesized closure,
    /// yields none. A Rust macro's arguments are an unparsed token tree and hold no call nodes.
    pub fn calls(&self) -> Vec<Call> {
        let call_kind = match self.language {
            Language::Python => "call",
            Language::Rust => "call_expression",
        };
        let root = self.tree.root_node();
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == call_kind
                && let Some(function) = node.child_by_field_name("function")
                && let Some((name, receiver)) = callee_name(function, self.language)
            {
                out.push(Call {
                    name_span: span_of(name),
                    name: self.source[name.start_byte()..name.end_byte()].to_string(),
                    receiver_span: receiver.map(span_of),
                });
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// Every declared alias binding in the file: Python `import a.b as c` / `from m import n as c`
    /// (`aliased_import` nodes), and Rust `use path as name;` / `pub use path as name;`
    /// (`use_as_clause` nodes).
    ///
    /// A plain `import x` or `use a::b;` (no `as` clause) declares no binding and contributes
    /// nothing — the join's import-alias rule has no evidence without an explicit local rename.
    pub fn alias_bindings(&self) -> Vec<AliasBinding> {
        match self.language {
            Language::Python => self.python_alias_bindings(),
            Language::Rust => self.rust_alias_bindings(),
        }
    }

    /// Python alias bindings, read from `aliased_import` nodes under `import`/`from ... import`
    /// statements.
    ///
    /// The target token span is the aliased name's own span as tree-sitter reports it: the full
    /// dotted name for `import a.b as c`, the plain name for `from m import n as c`. The alias span
    /// is the `alias` field's identifier.
    fn python_alias_bindings(&self) -> Vec<AliasBinding> {
        let root = self.tree.root_node();
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == "aliased_import"
                && let (Some(target), Some(alias)) =
                    (node.child_by_field_name("name"), node.child_by_field_name("alias"))
            {
                out.push(AliasBinding {
                    alias_name_span: span_of(alias),
                    target_token_span: span_of(target),
                    binding_span: span_of(node),
                });
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// Every Python relative import statement in the file, at any nesting depth, in no guaranteed
    /// order. Empty for a Rust tree.
    pub fn relative_imports(&self) -> Vec<RelativeImport> {
        if self.language != Language::Python {
            return Vec::new();
        }
        let root = self.tree.root_node();
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == "import_from_statement"
                && let Some(import) = self.relative_import(node)
            {
                out.push(import);
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// The relative import an `import_from_statement` node declares, or `None` for an absolute import.
    fn relative_import(&self, node: Node) -> Option<RelativeImport> {
        let module = node.child_by_field_name("module_name")?;
        if module.kind() != "relative_import" {
            return None;
        }
        let mut cursor = module.walk();
        let mut dots = 0;
        let mut components = Vec::new();
        for child in module.children(&mut cursor) {
            match child.kind() {
                "import_prefix" => dots = child.end_byte() - child.start_byte(),
                "dotted_name" => components = self.dotted_components(child),
                _ => {}
            }
        }
        let mut cursor = node.walk();
        let names = node
            .children_by_field_name("name", &mut cursor)
            .filter_map(|name| match name.kind() {
                "aliased_import" => name.child_by_field_name("name"),
                _ => Some(name),
            })
            .flat_map(|name| self.dotted_components(name))
            .collect();
        Some(RelativeImport {
            span: span_of(node),
            dots,
            module: components,
            names,
        })
    }

    /// The identifier texts of a `dotted_name` node.
    fn dotted_components(&self, node: Node) -> Vec<String> {
        self.source[node.start_byte()..node.end_byte()]
            .split('.')
            .map(|part| part.trim().to_string())
            .collect()
    }

    /// Rust alias bindings, read from `use_as_clause` nodes under `use`/`pub use` declarations.
    ///
    /// The target token span is the terminal segment of the `path` field: the whole node for a bare
    /// `identifier` path, or the `name` field's identifier for a `scoped_identifier` path
    /// (`a::b as c` → `b`). A path shape with no resolvable terminal segment contributes nothing.
    fn rust_alias_bindings(&self) -> Vec<AliasBinding> {
        let root = self.tree.root_node();
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == "use_as_clause"
                && let Some(path) = node.child_by_field_name("path")
                && let Some(alias) = node.child_by_field_name("alias")
                && let Some(target) = rust_use_path_terminal(path)
            {
                out.push(AliasBinding {
                    alias_name_span: span_of(alias),
                    target_token_span: span_of(target),
                    binding_span: span_of(node),
                });
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// The syntactic construct at `span`: the smallest **named** node containing it, with the
    /// operator token for operator-shaped expressions.
    ///
    /// Anonymous token nodes (a bare `?`, `==`, `[`) resolve to their named parent, and a span on
    /// whitespace inside an expression resolves to that expression — which is what lets the
    /// operator-desugar alignment rule match by construct instead of raw bytes (live operator spans
    /// are observed sitting adjacent to the sigil). A span inside an operand resolves to the
    /// operand's own node, never the surrounding expression, so the construct match stays exact.
    pub fn construct_at(&self, span: ByteSpan) -> Option<ConstructAt> {
        let root = self.tree.root_node();
        let end = span.end.max(span.start + 1).min(root.end_byte());
        let mut node = root.descendant_for_byte_range(span.start, end)?;
        while !node.is_named() {
            node = node.parent()?;
        }
        let operator = match node.kind() {
            // Binary and compound-assignment expressions expose the sigil as the `operator` field.
            "binary_expression" | "compound_assignment_expr" => node
                .child_by_field_name("operator")
                .and_then(|op| self.text_at(span_of(op)))
                .map(str::to_string),
            // A unary expression's sigil is its leading token (`-`, `!`, `*`).
            "unary_expression" => node.child(0).and_then(|c| self.text_at(span_of(c))).map(str::to_string),
            _ => None,
        };
        Some(ConstructAt {
            kind: node.kind().to_string(),
            span: span_of(node),
            operator,
        })
    }

    /// The shape of the range construct whose operator token (`..` or `..=`) is at `span`: which
    /// ends are present, and whether the operator is inclusive.
    ///
    /// Matches both `range_expression` (`a..b` and its four siblings) and `range_pattern` (a match
    /// arm's `1..=3`) uniformly — both are the same six shapes at the syntax layer, and `..=b` with
    /// no start operand has no unambiguous parse as a `range_expression` in the grammar. Returns
    /// `None` for a span anywhere else, including on a range's own operand.
    pub fn range_shape(&self, span: ByteSpan) -> Option<RangeShape> {
        let root = self.tree.root_node();
        let end = span.end.max(span.start + 1).min(root.end_byte());
        let node = root.descendant_for_byte_range(span.start, end)?;
        if node.is_named() || !matches!(node.kind(), ".." | "..=") {
            return None;
        }
        let parent = node.parent()?;
        if !matches!(parent.kind(), "range_expression" | "range_pattern") {
            return None;
        }
        // `range_pattern` exposes named operands under `left`/`right` fields; `range_expression`
        // exposes them as unnamed-field siblings of the operator token, so presence is read
        // positionally there instead.
        let (has_start, has_end) = if parent.kind() == "range_pattern" {
            (
                parent.child_by_field_name("left").is_some(),
                parent.child_by_field_name("right").is_some(),
            )
        } else {
            (
                node.prev_sibling().is_some_and(|s| s.is_named()),
                node.next_sibling().is_some_and(|s| s.is_named()),
            )
        };
        Some(RangeShape {
            has_start,
            has_end,
            inclusive: node.kind() == "..=",
        })
    }

    /// The self-type text of the nearest `impl` block enclosing `offset`, if any.
    ///
    /// Walks the ancestor chain to the innermost `impl_item` and reads its `type` field verbatim
    /// (generic arguments included — the caller strips them for base-name comparison). `Self`
    /// inside a trait body has no enclosing `impl` and yields `None`.
    pub fn enclosing_impl_self_type(&self, offset: usize) -> Option<String> {
        let root = self.tree.root_node();
        let mut node = root.descendant_for_byte_range(offset, offset);
        while let Some(n) = node {
            if n.kind() == "impl_item"
                && let Some(ty) = n.child_by_field_name("type")
            {
                return self.text_at(span_of(ty)).map(str::to_string);
            }
            node = n.parent();
        }
        None
    }

    /// The trait-name text of the nearest `impl` block enclosing `offset`, if any.
    ///
    /// Walks the ancestor chain to the innermost `impl_item` and reads its `trait` field verbatim
    /// (generic arguments included — the caller strips them for base-name comparison), the trait-side
    /// analog of [`Self::enclosing_impl_self_type`]. An inherent `impl` (no trait) and `Self` inside a
    /// trait body both yield `None`.
    pub fn enclosing_impl_trait_name(&self, offset: usize) -> Option<String> {
        let root = self.tree.root_node();
        let mut node = root.descendant_for_byte_range(offset, offset);
        while let Some(n) = node {
            if n.kind() == "impl_item"
                && let Some(tr) = n.child_by_field_name("trait")
            {
                return self.text_at(span_of(tr)).map(str::to_string);
            }
            node = n.parent();
        }
        None
    }

    /// Whether `span` sits on the name token of a module declaration — the identifier that is the
    /// `name` field of a `mod_item` (`mod name;` or `mod name { .. }`).
    ///
    /// A module symbol is referenced from every `use`/path segment naming it across the workspace;
    /// only the declaration site carries parent-module evidence, so callers deriving module
    /// containment must gate reference occurrences through this check rather than trusting any
    /// reference.
    pub fn is_module_declaration_name(&self, span: ByteSpan) -> bool {
        self.module_declaration_name_node(span).is_some()
    }

    /// The identifier node at `span` when it is the `name` field of a `mod_item`.
    fn module_declaration_name_node(&self, span: ByteSpan) -> Option<Node<'_>> {
        // Python has no `mod`-style declaration, so the module-chain locality rule this check backs
        // is inert for Python: every Python span reports no module-declaration site.
        if self.language != Language::Rust {
            return None;
        }
        let root = self.tree.root_node();
        let end = span.end.max(span.start + 1).min(root.end_byte());
        let mut node = root.descendant_for_byte_range(span.start, end)?;
        while !node.is_named() {
            node = node.parent()?;
        }
        if node.kind() != "identifier" {
            return None;
        }
        let parent = node.parent()?;
        let is_name = parent.kind() == "mod_item"
            && parent
                .child_by_field_name("name")
                .is_some_and(|name| span_of(name) == span_of(node));
        is_name.then_some(node)
    }

    /// Where the out-of-line `mod name;` declaration named at `name_span` asks for its file.
    ///
    /// `None` when `name_span` is not the name of a `mod name;` declaration (an inline `mod name { .. }`
    /// has no file). Rust only.
    pub fn module_file_request(&self, name_span: ByteSpan) -> Option<ModuleFileRequest> {
        let name = self.module_declaration_name_node(name_span)?;
        let item = name.parent()?;
        if item.child_by_field_name("body").is_some() {
            return None;
        }
        let path_attribute = preceding_attributes(item)
            .into_iter()
            .filter(|attr| self.attribute_path_terminal(*attr) == Some("path"))
            .find_map(|attr| {
                let literal = self.text_at(span_of(attr.child_by_field_name("value")?))?;
                Some(literal.strip_prefix('"')?.strip_suffix('"')?.to_string())
            });
        let mut inline_parents = Vec::new();
        let mut ancestor = item.parent();
        while let Some(node) = ancestor {
            if node.kind() == "mod_item"
                && let Some(parent_name) = node.child_by_field_name("name")
            {
                inline_parents.push(self.text_at(span_of(parent_name))?.to_string());
            }
            ancestor = node.parent();
        }
        inline_parents.reverse();
        Some(ModuleFileRequest {
            name: self.text_at(span_of(name))?.to_string(),
            inline_parents,
            path_attribute,
        })
    }

    /// The span of the terminal segment of the nearest enclosing use path, for a `span` sitting on a
    /// `self` token inside a `use_list` (`use a::walk::{self, x};` — the `self` resolves to `walk`).
    /// An aliased self-import (`use a::walk::{self as w};`) resolves the same way: the `self` sits
    /// one level deeper, as the path of a `use_as_clause` inside the list.
    ///
    /// Returns `None` for a `self` token anywhere else: a method's `self` parameter, a path-start
    /// `self::` reference (no enclosing `use_list`), or any span not on a `self` token at all.
    pub fn use_list_self_context(&self, span: ByteSpan) -> Option<ByteSpan> {
        let root = self.tree.root_node();
        let end = span.end.max(span.start + 1).min(root.end_byte());
        let mut node = root.descendant_for_byte_range(span.start, end)?;
        while !node.is_named() {
            node = node.parent()?;
        }
        if node.kind() != "self" {
            return None;
        }
        let mut holder = node.parent()?;
        if holder.kind() == "use_as_clause" {
            holder = holder.parent()?;
        }
        let use_list = Some(holder).filter(|p| p.kind() == "use_list")?;
        let scoped_use_list = use_list.parent().filter(|p| p.kind() == "scoped_use_list")?;
        let path = scoped_use_list.child_by_field_name("path")?;
        rust_use_path_terminal(path).map(span_of)
    }

    /// Whether `span` sits on a path-start `self` token — the leading segment of a `self::…` path
    /// (`use self::x;`, `self::helper()`), where the keyword names the containing module itself.
    ///
    /// A `self` anywhere else is not path-start: a method receiver or parameter, a use-list `self`
    /// (the use-list-self rule's shape), or a `self` as a use path's terminal segment.
    pub fn path_start_self(&self, span: ByteSpan) -> bool {
        let root = self.tree.root_node();
        let end = span.end.max(span.start + 1).min(root.end_byte());
        let Some(mut node) = root.descendant_for_byte_range(span.start, end) else {
            return false;
        };
        while !node.is_named() {
            let Some(parent) = node.parent() else {
                return false;
            };
            node = parent;
        }
        if node.kind() != "self" {
            return false;
        }
        node.parent().is_some_and(|parent| {
            matches!(parent.kind(), "scoped_identifier" | "scoped_use_list")
                && parent.child_by_field_name("path").is_some_and(|path| path == node)
        })
    }

    /// 1 plus the number of `super` path segments preceding `span`'s `super` token in the same path
    /// (`super::super::y` — the second `super` has depth 2). Returns `None` for a span not on a
    /// `super` token.
    ///
    /// A chained `super::super::...` path left-nests as `scoped_identifier { path: scoped_identifier {
    /// path: super, name: super }, name: ... }`, so the token sits at either the `path` or `name` field
    /// of its immediate `scoped_identifier` parent. A `path`-field `super` has no preceding segment at
    /// its own level (it is the chain's leftmost token). A `name`-field `super` is preceded by every
    /// `super` in its parent's `path` subtree — that subtree is itself the rest of the chain, so it is
    /// counted directly rather than walking further up.
    pub fn super_chain_depth(&self, span: ByteSpan) -> Option<usize> {
        let root = self.tree.root_node();
        let end = span.end.max(span.start + 1).min(root.end_byte());
        let mut node = root.descendant_for_byte_range(span.start, end)?;
        while !node.is_named() {
            node = node.parent()?;
        }
        if node.kind() != "super" {
            return None;
        }
        let Some(parent) = node.parent().filter(|p| p.kind() == "scoped_identifier") else {
            // A bare `super` with no `scoped_identifier` parent (e.g. `use super;`) is its own,
            // unpreceded segment.
            return Some(1);
        };
        if parent.child_by_field_name("name").is_some_and(|n| n == node) {
            let preceding = parent.child_by_field_name("path").map(count_super_tokens).unwrap_or(0);
            Some(preceding + 1)
        } else {
            Some(1)
        }
    }

    /// The chain of `attribute`/`dotted_name` node spans enclosing `span`, innermost first (Python).
    ///
    /// A dotted construct is the parser's own grouping of a qualified reference (`h2.connection` is
    /// the enclosing construct of the `h2` token inside `h2.connection.H2Connection(...)`), so a
    /// prefix-token occurrence can retry evidence against the wider text the parser sees, without
    /// re-deriving dotted-name grouping by hand. A span outside any dotted construct yields an empty
    /// chain.
    pub fn enclosing_dotted_constructs(&self, span: ByteSpan) -> Vec<ByteSpan> {
        let root = self.tree.root_node();
        let end = span.end.max(span.start + 1).min(root.end_byte());
        let mut chain = Vec::new();
        let mut node = root.descendant_for_byte_range(span.start, end);
        while let Some(n) = node {
            if matches!(n.kind(), "attribute" | "dotted_name") {
                chain.push(span_of(n));
            }
            node = n.parent();
        }
        chain
    }

    /// The span of the first (leftmost) component of the Rust path whose final component is the name
    /// token at `name_span`: `libbin` for the `load` of `libbin::util::load`, for a value path
    /// (`scoped_identifier`) or a type path (`scoped_type_identifier`).
    ///
    /// Returns `None` when the token is not the final component of a path, or when the path does not
    /// start with a plain identifier (`crate::`, `self::`, `super::`, or a leading `::`).
    pub fn rust_path_first_component(&self, name_span: ByteSpan) -> Option<ByteSpan> {
        if self.language != Language::Rust {
            return None;
        }
        let mut path = self
            .tree
            .root_node()
            .descendant_for_byte_range(name_span.start, name_span.end)?
            .parent()
            .filter(|parent| {
                is_rust_scoped_path(*parent)
                    && parent
                        .child_by_field_name("name")
                        .is_some_and(|name| span_of(name) == name_span)
            })?;
        loop {
            let first = path.child_by_field_name("path")?;
            if is_rust_scoped_path(first) {
                path = first;
            } else {
                return (first.kind() == "identifier").then(|| span_of(first));
            }
        }
    }

    /// Every persisted declaration in the file, each with its name and full span.
    pub fn all_declarations(&self) -> Vec<SyntaxDeclaration> {
        let root = self.tree.root_node();
        let kinds = declaration_kinds(self.language);
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if kinds.contains(&node.kind())
                && let Some(name_span) = declaration_name_span(node)
            {
                out.push(declaration_of(node, name_span));
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// The name spans of every declaration bearing an attribute whose path's terminal segment is
    /// `test` (`#[test]`, `#[tokio::test]`, `#[sqlx::test]`) — the test-attribute classification
    /// signal. Rust only; empty for other languages.
    pub fn test_attributed_declaration_names(&self) -> Vec<ByteSpan> {
        if self.language != Language::Rust {
            return Vec::new();
        }
        let root = self.tree.root_node();
        let kinds = declaration_kinds(self.language);
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if kinds.contains(&node.kind())
                && let Some(name_span) = declaration_name_span(node)
                && preceding_attributes(node)
                    .into_iter()
                    .any(|attr| self.attribute_path_terminal(attr) == Some("test"))
            {
                out.push(name_span);
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// Every module gated to the test configuration (`#[cfg(test)] mod …`), inline bodies and
    /// out-of-line `mod name;` declarations alike. Rust only; empty for other languages.
    pub fn cfg_test_modules(&self) -> Vec<CfgTestModule> {
        if self.language != Language::Rust {
            return Vec::new();
        }
        let root = self.tree.root_node();
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == "mod_item"
                && let Some(name) = node.child_by_field_name("name")
                && preceding_attributes(node)
                    .into_iter()
                    .any(|attr| self.is_cfg_test(attr))
            {
                out.push(CfgTestModule {
                    name_span: span_of(name),
                    inline_span: node.child_by_field_name("body").map(|_| span_of(node)),
                });
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// The name spans of every out-of-line module declaration (`mod name;` with no inline body) —
    /// the sites through which test-configuration gating reaches a module body living in its own
    /// document. Rust only; empty for other languages.
    pub fn out_of_line_module_names(&self) -> Vec<ByteSpan> {
        if self.language != Language::Rust {
            return Vec::new();
        }
        let root = self.tree.root_node();
        let mut out = Vec::new();
        let mut cursor = root.walk();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == "mod_item"
                && node.child_by_field_name("body").is_none()
                && let Some(name) = node.child_by_field_name("name")
            {
                out.push(span_of(name));
            }
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        out
    }

    /// The terminal segment text of an attribute's path (`tokio::test` → `test`; `test` → `test`),
    /// or `None` for a path shape with no resolvable terminal segment.
    fn attribute_path_terminal(&self, attr: Node) -> Option<&str> {
        let path = attr.named_child(0)?;
        let terminal = match path.kind() {
            "identifier" => path,
            "scoped_identifier" => path.child_by_field_name("name")?,
            _ => return None,
        };
        self.text_at(span_of(terminal))
    }

    /// Whether an attribute is the test-configuration gate `#[cfg(test)]` — the `cfg` path with
    /// exactly the `test` argument.
    fn is_cfg_test(&self, attr: Node) -> bool {
        if self.attribute_path_terminal(attr) != Some("cfg") {
            return false;
        }
        let Some(args) = attr.child_by_field_name("arguments") else {
            return false;
        };
        let Some(text) = self.text_at(span_of(args)) else {
            return false;
        };
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        compact == "(test)"
    }

    /// The signature and interface tier content for `decl`.
    ///
    /// Total: a declaration whose node can no longer be located in this tree (a stale or fabricated
    /// [`SyntaxDeclaration`]) or whose kind carries no specific extraction rule degrades to
    /// signature = the full declaration text, interface = signature — never a panic or an error.
    pub fn declaration_tiers(&self, decl: &SyntaxDeclaration) -> DeclarationTiers {
        let full_text = || self.text_at(decl.full_span).unwrap_or_default().to_string();
        let Some(node) = self.locate_declaration_node(decl) else {
            let signature = full_text();
            return DeclarationTiers {
                interface: signature.clone(),
                signature,
                header_end: decl.full_span.end,
            };
        };
        match self.language {
            Language::Rust => self.rust_declaration_tiers(node, decl, full_text),
            Language::Python if node.kind() == "expression_statement" => self.python_variable_tiers(node, decl),
            Language::Python => self.python_declaration_tiers(node, decl, full_text),
        }
    }

    /// The document-level documentation, if the document opens with one: Rust's leading `//!`/`/*!
    /// */` run, or a Python module's docstring (its first statement, when it is a string expression).
    pub fn module_documentation(&self) -> Option<String> {
        match self.language {
            Language::Rust => self.rust_module_documentation(),
            Language::Python => self.python_module_documentation(),
        }
    }

    /// The spelled token sequence within `span`, comments, documentation, Rust attributes, and Python
    /// decorators excluded — the input to the clone-equivalence keys.
    ///
    /// Every token carries its class: an identifier (a name a consistent renaming may substitute),
    /// a literal (a value a consistent substitution may replace, emitted whole — a string literal
    /// is one token, not its quote and content pieces), or plain structure (keywords, punctuation,
    /// operators). Whitespace never appears (the tree carries none), and comment nodes, Python
    /// docstrings, attribute items, and decorators are skipped, so two sources differing only in
    /// layout, comments, documentation, attributes, or decorators spell the same sequence.
    ///
    /// Every token also carries whether it is data: a literal, a sign directly before a numeric
    /// literal ([`is_numeric_sign`]), a punctuation token ([`is_punctuation`]), or a token within a
    /// record literal's structure ([`record_structure_kinds`]).
    pub fn spelled_tokens(&self, span: ByteSpan) -> Vec<SpelledToken> {
        let root = self.tree.root_node();
        let record_structure = record_structure_kinds(self.language);
        let mut out = Vec::new();
        let mut cursor = root.walk();
        // Each node carries whether it lies within a record literal's structure.
        let mut stack = vec![(root, false)];
        while let Some((node, in_record)) = stack.pop() {
            if node.end_byte() <= span.start || node.start_byte() >= span.end {
                continue;
            }
            let kind = node.kind();
            if comment_kinds(self.language).contains(&kind) || attribute_kinds(self.language).contains(&kind) {
                continue;
            }
            if self.language == Language::Python
                && matches!(kind, "string" | "concatenated_string")
                && is_python_docstring(node, &self.source)
            {
                continue;
            }
            if literal_kinds(self.language).contains(&kind) {
                if let Some(text) = self.source.get(node.start_byte()..node.end_byte()) {
                    out.push(SpelledToken {
                        class: TokenClass::Literal,
                        text: text.to_string(),
                        start: node.start_byte(),
                        data: true,
                    });
                }
                continue;
            }
            if node.child_count() == 0 {
                let Some(text) = self.source.get(node.start_byte()..node.end_byte()) else {
                    continue;
                };
                if text.is_empty() {
                    continue;
                }
                let class = if identifier_kinds(self.language).contains(&kind) {
                    TokenClass::Identifier
                } else {
                    TokenClass::Other
                };
                let data = in_record
                    || (class == TokenClass::Other
                        && (is_punctuation(self.language, text) || is_numeric_sign(node, self.language)));
                out.push(SpelledToken {
                    class,
                    text: text.to_string(),
                    start: node.start_byte(),
                    data,
                });
                continue;
            }
            // Children are pushed in reverse so the stack pops them in source order.
            let children: Vec<(Node, bool)> = node
                .children(&mut cursor)
                .enumerate()
                .map(|(index, child)| {
                    let field = u32::try_from(index)
                        .ok()
                        .and_then(|index| node.field_name_for_child(index));
                    let opens = record_structure
                        .iter()
                        .any(|&(parent, at)| parent == kind && (at.is_none() || at == field));
                    (child, in_record || opens)
                })
                .collect();
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
        // Overlapping shapes (a literal wrapping another node kind) cannot reorder tokens, but the
        // stack walk guarantees source order only per level; sort by position to make it total.
        out.sort_by_key(|token| token.start);
        out
    }

    /// The tree-sitter node backing `decl`: the smallest node containing its name span, walked up to
    /// the ancestor whose kind matches `decl.node_kind`. `None` when no such ancestor exists (the
    /// declaration does not correspond to any node in this tree).
    fn locate_declaration_node(&self, decl: &SyntaxDeclaration) -> Option<Node<'_>> {
        let root = self.tree.root_node();
        if decl.name_span.start >= root.end_byte() {
            return None;
        }
        let end = decl.name_span.end.max(decl.name_span.start + 1).min(root.end_byte());
        let mut node = root.descendant_for_byte_range(decl.name_span.start, end)?;
        loop {
            if node.kind() == decl.node_kind {
                return Some(node);
            }
            node = node.parent()?;
        }
    }

    /// Rust tier extraction for a located declaration node.
    ///
    /// The signature spans from the declaration's start — extended backward over a contiguous run of
    /// preceding `attribute_item` siblings, since attributes are part of the declaration form — through
    /// its body delimiter (the `body` field's start, for a brace-delimited body) or its own end when it
    /// has no distinct body. The interface extends that same end point backward to the start of the
    /// contiguous outer-doc-comment run immediately above the declaration (tolerating attributes
    /// interleaved between the docs and the item), so it is a single contiguous source slice.
    fn rust_declaration_tiers(
        &self,
        node: Node,
        decl: &SyntaxDeclaration,
        full_text: impl Fn() -> String,
    ) -> DeclarationTiers {
        let source = &self.source;
        let attr_start = rust_declaration_start(node);
        let signature_end = rust_braced_body_start(node)
            .or_else(|| rust_value_start(node))
            .unwrap_or(decl.full_span.end);
        let signature = source
            .get(attr_start..signature_end)
            .map(|s| s.trim_end().to_string())
            .unwrap_or_else(&full_text);
        let interface = match rust_outer_doc_run_start(node) {
            Some(doc_start) => source
                .get(doc_start.min(attr_start)..signature_end)
                .map(|s| s.trim_end().to_string())
                .unwrap_or_else(|| signature.clone()),
            None => signature.clone(),
        };
        // A bound value is not a body for the header: a `const` or `static` item's header is its
        // whole span.
        let header_end = rust_braced_body_start(node).unwrap_or(decl.full_span.end);
        DeclarationTiers {
            signature,
            interface,
            header_end: header_end.min(decl.full_span.end),
        }
    }

    /// Python tier extraction for a located declaration node.
    ///
    /// The signature spans from the declaration's start (decorators included — `decl.full_span`
    /// already starts at the `decorated_definition` wrapper when one wraps the declaration) through the
    /// header-ending `:` token — cut at the token itself, not at the body's start, because a comment
    /// between the header and the body sits outside the `body` field and must not leak into the
    /// signature. The interface extends that same start through the end of the body's docstring (its
    /// first statement, when it is a string expression), the Python analog of the Rust doc-comment run.
    fn python_declaration_tiers(
        &self,
        node: Node,
        decl: &SyntaxDeclaration,
        full_text: impl Fn() -> String,
    ) -> DeclarationTiers {
        let source = &self.source;
        let body = node.child_by_field_name("body");
        let signature_end = python_header_end(node)
            .or_else(|| body.map(|b| b.start_byte()))
            .unwrap_or(decl.full_span.end);
        let signature = source
            .get(decl.full_span.start..signature_end)
            .map(|s| s.trim_end().to_string())
            .unwrap_or_else(&full_text);
        let docstring_end = body
            .and_then(|b| python_leading_docstring(b, source))
            .map(|d| d.end_byte());
        let interface = match docstring_end {
            Some(end) => source
                .get(decl.full_span.start..end)
                .map(|s| s.trim_end().to_string())
                .unwrap_or_else(|| signature.clone()),
            None => signature.clone(),
        };
        DeclarationTiers {
            signature,
            interface,
            header_end: signature_end.min(decl.full_span.end),
        }
    }

    /// Python tier extraction for a module or class variable: the signature is the name and any
    /// annotation, ending before the `=` that introduces the value; a bare annotation has no value,
    /// so its signature is the whole statement. A variable has no documentation of its own.
    fn python_variable_tiers(&self, node: Node, decl: &SyntaxDeclaration) -> DeclarationTiers {
        let signature_end = node
            .named_child(0)
            .and_then(python_assignment_equals)
            .map_or(decl.full_span.end, |equals| equals.start_byte());
        let signature = self
            .source
            .get(decl.full_span.start..signature_end)
            .map(|s| s.trim_end().to_string())
            .unwrap_or_else(|| self.text_at(decl.full_span).unwrap_or_default().to_string());
        DeclarationTiers {
            interface: signature.clone(),
            signature,
            header_end: decl.full_span.end,
        }
    }

    /// Rust document-level documentation: the leading inner-doc-comment run (`//!`, `/*! */`) at the
    /// start of the document, tolerating interleaved inner attributes (`#![...]`). `None` when the
    /// document does not open with an inner doc comment.
    fn rust_module_documentation(&self) -> Option<String> {
        let root = self.tree.root_node();
        let mut cursor = root.walk();
        let mut first: Option<usize> = None;
        let mut last: Option<usize> = None;
        for child in root.named_children(&mut cursor) {
            if is_inner_doc_comment(child) {
                first.get_or_insert(child.start_byte());
                last = Some(child.end_byte());
                continue;
            }
            if child.kind() == "inner_attribute_item" {
                continue;
            }
            break;
        }
        let (start, end) = (first?, last?);
        self.text_at(ByteSpan { start, end }).map(str::to_string)
    }

    /// Python document-level documentation: the module's docstring — the document's first statement,
    /// when it is an expression statement holding a string.
    fn python_module_documentation(&self) -> Option<String> {
        let root = self.tree.root_node();
        let docstring = python_leading_docstring(root, &self.source)?;
        self.text_at(span_of(docstring)).map(str::to_string)
    }
}

/// The terminal identifier token of a type or trait node: the identifier inside a generic type
/// (`From<Arg>` → `From`), the terminal segment of a qualified path (`fmt::Display` → `Display`), or
/// the bare identifier itself. Returns `None` for a shape carrying no resolvable name token.
fn name_token(node: Node) -> Option<Node> {
    match node.kind() {
        "type_identifier" | "identifier" => Some(node),
        "generic_type" => node.child_by_field_name("type").and_then(name_token),
        "scoped_type_identifier" | "scoped_identifier" => node.child_by_field_name("name").and_then(name_token),
        _ => None,
    }
}

/// The comment node kinds for `language` — excluded from the spelled token sequence. Rust doc
/// comments are comment nodes, so they are excluded with the rest; a Python docstring is a string
/// node, excluded separately by [`is_python_docstring`].
fn comment_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => &["line_comment", "block_comment"],
        Language::Python => &["comment"],
    }
}

/// The attribute and decorator node kinds for `language` — excluded from the spelled token
/// sequence wherever they appear.
fn attribute_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => &["attribute_item", "inner_attribute_item"],
        Language::Python => &["decorator"],
    }
}

/// The literal node kinds for `language` — each emitted as one whole token of class
/// [`TokenClass::Literal`], never decomposed into its quote or content pieces.
fn literal_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => &[
            "integer_literal",
            "float_literal",
            "string_literal",
            "raw_string_literal",
            "char_literal",
            "byte_literal",
            "byte_string_literal",
            "raw_byte_string_literal",
            "boolean_literal",
        ],
        Language::Python => &["integer", "float", "string", "true", "false", "none"],
    }
}

/// The record-literal structure of `language`, as `(node kind, field)` pairs: every token within
/// the child at `field` of a node of that kind, or within any of its children when `field` is
/// `None`, is a data token. Rust classifies the type name that opens a struct expression, the field
/// name of each field initializer, and each shorthand field initializer. Python classifies none: a
/// dictionary's keys are already literals, and a call that builds a record is code.
fn record_structure_kinds(language: Language) -> &'static [(&'static str, Option<&'static str>)] {
    match language {
        Language::Rust => &[
            ("struct_expression", Some("name")),
            ("field_initializer", Some("field")),
            ("shorthand_field_initializer", None),
        ],
        Language::Python => &[],
    }
}

/// Whether a structural token of `language` is punctuation: its text consists only of the
/// bracketing and separating characters `, ; : ( ) [ ] { }`, or, in Rust, is the `&` that borrows a
/// slice or array literal, so a table of borrowed rows (`&[&["a", "b"], &["c"]]`) stays one stretch
/// of data.
fn is_punctuation(language: Language, text: &str) -> bool {
    let separators = !text.is_empty() && text.chars().all(|c| ",;:()[]{}".contains(c));
    separators || (language == Language::Rust && text == "&")
}

/// The node kinds of `language` that apply a sign to an operand, and its numeric literal kinds.
fn signed_number_kinds(language: Language) -> (&'static [&'static str], &'static [&'static str]) {
    match language {
        Language::Rust => (
            &["unary_expression", "negative_literal"],
            &["integer_literal", "float_literal"],
        ),
        Language::Python => (&["unary_operator"], &["integer", "float"]),
    }
}

/// Whether the leaf `node` is a sign (`-` or `+`) that directly precedes a numeric literal as its
/// operand, so a table of negative numbers stays one stretch of data. A binary minus is never one.
fn is_numeric_sign(node: Node, language: Language) -> bool {
    let (signed, numbers) = signed_number_kinds(language);
    matches!(node.kind(), "-" | "+")
        && node.parent().is_some_and(|parent| signed.contains(&parent.kind()))
        && node
            .next_sibling()
            .is_some_and(|operand| numbers.contains(&operand.kind()))
}

/// The identifier node kinds for `language` — leaf tokens of class [`TokenClass::Identifier`].
fn identifier_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => &[
            "identifier",
            "field_identifier",
            "type_identifier",
            "shorthand_field_identifier",
        ],
        Language::Python => &["identifier"],
    }
}

/// Whether a node is an identifier-like name node for `language`.
///
/// An `integer_literal` is a name node only when it is the `field` child of a `field_expression` —
/// a Rust tuple-field index (`x.0`). The same node kind anywhere else (a standalone literal, an
/// array length) is ordinary syntax, not a name.
fn is_name_node(node: Node, language: Language) -> bool {
    if name_node_kinds(language).contains(&node.kind()) {
        return true;
    }
    language == Language::Rust && node.kind() == "integer_literal" && is_tuple_field_index(node)
}

/// Whether `node` is the `field` child of a `field_expression` — the tuple-field index position
/// (`x.0` → the `0`).
fn is_tuple_field_index(node: Node) -> bool {
    node.parent().is_some_and(|parent| {
        parent.kind() == "field_expression" && parent.child_by_field_name("field").is_some_and(|field| field == node)
    })
}

/// Whether a node is a Rust value path (`a::b`) or type path (`A::B` in a type position).
fn is_rust_scoped_path(node: Node) -> bool {
    matches!(node.kind(), "scoped_identifier" | "scoped_type_identifier")
}

/// The terminal segment of a Rust `use_as_clause`'s `path` field: the node itself for a bare
/// `identifier` or the path keyword `crate`/`self`/`super`, or the `name` field's identifier for a
/// `scoped_identifier` (`a::b` → `b`). Returns `None` for a path shape with no resolvable terminal
/// segment.
fn rust_use_path_terminal(node: Node) -> Option<Node> {
    match node.kind() {
        "identifier" | "crate" | "self" | "super" => Some(node),
        "scoped_identifier" => node.child_by_field_name("name"),
        _ => None,
    }
}

/// The number of `super` tokens in `node`'s own path chain: 1 if `node` is itself a `super` token, or
/// the count within its `path` field plus its own `name`-field `super` (if any) when `node` is a
/// `scoped_identifier`. Zero for any other shape.
fn count_super_tokens(node: Node) -> usize {
    match node.kind() {
        "super" => 1,
        "scoped_identifier" => {
            let path_count = node.child_by_field_name("path").map(count_super_tokens).unwrap_or(0);
            let name_count = node.child_by_field_name("name").is_some_and(|n| n.kind() == "super") as usize;
            path_count + name_count
        }
        _ => 0,
    }
}

/// The terminal identifier token of a Python base-class expression: the bare identifier, or the
/// terminal segment of a dotted name (`module.Base` → `Base`). Returns `None` for a shape carrying
/// no resolvable name token (a call, a subscript, a keyword argument).
fn python_base_name_token(node: Node) -> Option<Node> {
    match node.kind() {
        "identifier" => Some(node),
        "attribute" => node.child_by_field_name("attribute").and_then(python_base_name_token),
        _ => None,
    }
}

/// The name-token spans of the `function_item`s that are direct children of an `impl_item`'s body.
fn impl_function_name_spans(impl_node: Node) -> Vec<ByteSpan> {
    let Some(body) = impl_node.child_by_field_name("body") else {
        return Vec::new();
    };
    let mut cursor = body.walk();
    body.named_children(&mut cursor)
        .filter(|item| item.kind() == "function_item")
        .filter_map(|item| item.child_by_field_name("name"))
        .map(span_of)
        .collect()
}

/// Collects the names bound by the statements of a Python class body (or a compound statement's
/// block within it) into `out`.
///
/// Reports function and class definitions, assignments with a value (every plain-identifier target
/// of a tuple, list, or chained assignment; attribute and subscript targets bind no class name), and
/// imports. An annotation without a value creates no attribute and is skipped. Statements nested in
/// `if`, `try`, `with`, `for`, and `while` blocks are included because they bind class-level names;
/// function bodies are never entered.
fn collect_class_bindings(block: Node, source: &str, out: &mut Vec<ClassBinding>) {
    let mut cursor = block.walk();
    for stmt in block.named_children(&mut cursor) {
        match stmt.kind() {
            "function_definition" | "class_definition" | "decorated_definition" => {
                let def = if stmt.kind() == "decorated_definition" {
                    stmt.child_by_field_name("definition")
                } else {
                    Some(stmt)
                };
                if let Some(def) = def
                    && let Some(name) = def.child_by_field_name("name")
                {
                    let kind = if def.kind() == "function_definition" {
                        ClassBindingKind::Function
                    } else {
                        ClassBindingKind::Other
                    };
                    push_binding(out, source, name, kind);
                }
            }
            "expression_statement" => {
                let mut assignment = stmt.named_child(0).filter(|n| n.kind() == "assignment");
                // A chain `a = b = 1` nests the next assignment in the `right` field.
                while let Some(assign) = assignment {
                    if assign.child_by_field_name("right").is_some()
                        && let Some(left) = assign.child_by_field_name("left")
                    {
                        let mut targets = Vec::new();
                        plain_identifier_targets(left, &mut targets);
                        for target in targets {
                            push_binding(out, source, target, ClassBindingKind::Other);
                        }
                    }
                    assignment = assign.child_by_field_name("right").filter(|n| n.kind() == "assignment");
                }
            }
            "import_statement" | "import_from_statement" => {
                let mut names = stmt.walk();
                for item in stmt.children_by_field_name("name", &mut names) {
                    let bound = match item.kind() {
                        "aliased_import" => item.child_by_field_name("alias"),
                        // `import a.b` binds `a`; `from m import n` binds `n`.
                        "dotted_name" if stmt.kind() == "import_statement" => item.named_child(0),
                        "dotted_name" => item.named_children(&mut item.walk()).last(),
                        _ => None,
                    };
                    if let Some(bound) = bound {
                        push_binding(out, source, bound, ClassBindingKind::Other);
                    }
                }
            }
            "if_statement" | "try_statement" | "with_statement" | "for_statement" | "while_statement" => {
                collect_compound_bindings(stmt, source, out);
            }
            _ => {}
        }
    }
}

/// Appends the name token `node` to `out` as a class-body binding of `kind`.
fn push_binding(out: &mut Vec<ClassBinding>, source: &str, node: Node, kind: ClassBindingKind) {
    out.push(ClassBinding {
        name: source[node.start_byte()..node.end_byte()].to_string(),
        name_span: span_of(node),
        kind,
    });
}

/// Recurses [`collect_class_bindings`] into every block directly inside a compound statement or its
/// `elif` / `else` / `except` / `finally` clauses.
fn collect_compound_bindings(compound: Node, source: &str, out: &mut Vec<ClassBinding>) {
    let mut cursor = compound.walk();
    for child in compound.named_children(&mut cursor) {
        match child.kind() {
            "block" => collect_class_bindings(child, source, out),
            "elif_clause" | "else_clause" | "except_clause" | "except_group_clause" | "finally_clause" => {
                collect_compound_bindings(child, source, out);
            }
            _ => {}
        }
    }
}

/// The plain identifiers among an assignment target, looking through tuple and list patterns.
fn plain_identifier_targets<'t>(node: Node<'t>, out: &mut Vec<Node<'t>>) {
    match node.kind() {
        "identifier" => out.push(node),
        "pattern_list" | "tuple_pattern" | "list_pattern" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                plain_identifier_targets(child, out);
            }
        }
        _ => {}
    }
}

/// The byte span of a declaration node's `name` field, if it has one.
///
/// Most Rust item nodes and both Python declaration nodes (`class_definition`,
/// `function_definition`) expose their name under the `name` field directly. `impl_item` has no
/// `name` field; its `type` field's identifier is the attribution anchor instead. Python's `module`
/// node has no name field at all — it is the document itself, so it is excluded from both the
/// enclosing-declaration chain and the enumeration this gates, exactly as Rust's top level (no
/// wrapping declaration) is.
fn declaration_name_span(node: Node) -> Option<ByteSpan> {
    if node.kind() == "expression_statement" {
        return python_variable_name(node).map(span_of);
    }
    if let Some(name) = node.child_by_field_name("name") {
        return Some(span_of(name));
    }
    // `impl_item` has no `name` field; use its `type` field's identifier as the attribution anchor.
    if node.kind() == "impl_item"
        && let Some(ty) = node.child_by_field_name("type")
    {
        return Some(span_of(ty));
    }
    None
}

/// The declaration an attribute or decorator `node` applies to, with its name span. A Rust
/// `attribute_item` applies to the next sibling that is not another attribute or a comment; an inner
/// attribute is a different node kind and applies to nothing here. A Python `decorator` applies to the
/// definition its `decorated_definition` wraps.
fn attributed_declaration<'t>(node: Node<'t>, kinds: &[&str]) -> Option<(Node<'t>, ByteSpan)> {
    let target = match node.kind() {
        "attribute_item" => {
            let mut sibling = node.next_sibling();
            while let Some(s) =
                sibling.filter(|s| matches!(s.kind(), "attribute_item" | "line_comment" | "block_comment"))
            {
                sibling = s.next_sibling();
            }
            sibling?
        }
        "decorator" => node.parent()?.child_by_field_name("definition")?,
        _ => return None,
    };
    let name_span = kinds
        .contains(&target.kind())
        .then(|| declaration_name_span(target))??;
    Some((target, name_span))
}

/// The declaration `node` is, with its name span already read.
fn declaration_of(node: Node, name_span: ByteSpan) -> SyntaxDeclaration {
    SyntaxDeclaration {
        node_kind: node.kind().to_string(),
        name_span,
        full_span: declaration_full_span(node),
        member: member_kind(node),
    }
}

impl MemberKind {
    /// The persisted symbol kind a member of this kind has under every backend.
    pub fn symbol_kind_tag(self) -> &'static str {
        match self {
            MemberKind::Field => "field",
            MemberKind::Variant => "enum_member",
            MemberKind::ClassVariable | MemberKind::ModuleVariable => "variable",
        }
    }

    /// Whether a member of this kind may contribute a passage to the search corpus.
    pub fn may_contribute(self) -> bool {
        self == MemberKind::ModuleVariable
    }
}

/// The member kind of a declaration node, `None` for a standalone declaration.
fn member_kind(node: Node) -> Option<MemberKind> {
    match node.kind() {
        "field_declaration" => Some(MemberKind::Field),
        "enum_variant" => Some(MemberKind::Variant),
        "expression_statement" => python_variable_scope(node),
        _ => None,
    }
}

/// The target identifier of a Python statement that assigns one plain name, annotated or not and
/// with or without a value, at module or class scope. A tuple, list, attribute, or subscript target,
/// a chained assignment, and an augmented assignment are not variable declarations.
fn python_variable_name(statement: Node) -> Option<Node> {
    let assignment = statement.named_child(0).filter(|child| child.kind() == "assignment")?;
    let target = assignment
        .child_by_field_name("left")
        .filter(|target| target.kind() == "identifier")?;
    let chained = assignment
        .child_by_field_name("right")
        .is_some_and(|value| value.kind() == "assignment");
    (!chained && python_variable_scope(statement).is_some()).then_some(target)
}

/// The variable scope a Python statement sits at. Only a module body or a class body is a scope and
/// only a function or lambda ends the search without one; every other enclosing node (`if`, `try`,
/// `with`, `for`, `while`, `match`) is transparent.
fn python_variable_scope(statement: Node) -> Option<MemberKind> {
    let mut ancestor = statement.parent();
    while let Some(node) = ancestor {
        match node.kind() {
            "module" => return Some(MemberKind::ModuleVariable),
            "class_definition" => return Some(MemberKind::ClassVariable),
            "function_definition" | "lambda" => return None,
            _ => ancestor = node.parent(),
        }
    }
    None
}

/// The `=` token that introduces an assignment's value, if it has one.
fn python_assignment_equals(assignment: Node) -> Option<Node> {
    let mut cursor = assignment.walk();
    assignment
        .children(&mut cursor)
        .find(|child| !child.is_named() && child.kind() == "=")
}

/// The full byte span persisted for a declaration node.
///
/// A Python declaration wrapped in `decorated_definition` (`@deco\ndef f(): ...`) persists the
/// wrapper's span so decorators are included in the declaration's body; a Rust declaration starts at
/// its first attribute; every other declaration persists its own span.
fn declaration_full_span(node: Node) -> ByteSpan {
    match node.parent() {
        Some(parent) if parent.kind() == "decorated_definition" => span_of(parent),
        _ => ByteSpan {
            start: rust_declaration_start(node),
            end: node.end_byte(),
        },
    }
}

/// The attribute nodes preceding a declaration: the `attribute` child of each `attribute_item`
/// sibling above it, tolerating interleaved comments, stopping at the first other sibling.
fn preceding_attributes(node: Node) -> Vec<Node> {
    let mut attrs = Vec::new();
    let mut sibling = node.prev_sibling();
    while let Some(s) = sibling {
        match s.kind() {
            "attribute_item" => {
                if let Some(attr) = s.named_child(0) {
                    attrs.push(attr);
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = s.prev_sibling();
    }
    attrs
}

/// The byte offset where a Rust declaration starts: its first attribute, found in the contiguous run
/// of `attribute_item`s and comments directly above it, else the node's own start. A comment above the
/// first attribute is outside; comments between attributes, or before the item, are inside.
pub(crate) fn rust_declaration_start(node: Node) -> usize {
    let mut start = node.start_byte();
    let mut sibling = node.prev_sibling();
    while let Some(s) = sibling {
        match s.kind() {
            "attribute_item" => start = s.start_byte(),
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = s.prev_sibling();
    }
    start
}

/// The byte offset of a Rust item's brace-delimited body, if it has one distinct from its declaration
/// form.
///
/// Every item kind with a `body` field is brace-delimited except `struct_item` and `enum_variant`,
/// whose body is brace-delimited (`field_declaration_list`, a named struct or struct-like variant)
/// only sometimes — a tuple's body is parenthesized (`ordered_field_declaration_list`), which does
/// not count as a distinct body cut point; a unit struct or variant has no body field at all.
fn rust_braced_body_start(node: Node) -> Option<usize> {
    let body = node.child_by_field_name("body")?;
    if matches!(node.kind(), "struct_item" | "enum_variant") && body.kind() != "field_declaration_list" {
        return None;
    }
    Some(body.start_byte())
}

/// The byte offset of the `=` before the value of a `const` or `static` item that has one.
fn rust_value_start(node: Node) -> Option<usize> {
    if !matches!(node.kind(), "const_item" | "static_item") {
        return None;
    }
    node.child_by_field_name("value")?;
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| !child.is_named() && child.kind() == "=")
        .map(|equals| equals.start_byte())
}

/// The byte offset of the first comment in the contiguous outer-doc-comment run immediately above a
/// Rust item, if any: walks preceding siblings, tolerating interposed `attribute_item` nodes, and
/// stops at the first sibling that is neither an outer doc comment nor an attribute — the doc run's
/// association point.
fn rust_outer_doc_run_start(node: Node) -> Option<usize> {
    let mut doc_start = None;
    let mut sibling = node.prev_sibling();
    while let Some(s) = sibling {
        if s.kind() == "attribute_item" {
            sibling = s.prev_sibling();
            continue;
        }
        if is_outer_doc_comment(s) {
            doc_start = Some(s.start_byte());
            sibling = s.prev_sibling();
            continue;
        }
        break;
    }
    doc_start
}

/// Whether `node` is an outer doc comment (`///` or `/** */`) — a `line_comment`/`block_comment` node
/// carrying tree-sitter's `outer` field. An inner doc comment (`//!`, `/*! */`, the `inner` field)
/// never attaches to an item.
fn is_outer_doc_comment(node: Node) -> bool {
    matches!(node.kind(), "line_comment" | "block_comment") && node.child_by_field_name("outer").is_some()
}

/// Whether `node` is an inner doc comment (`//!` or `/*! */`) — a `line_comment`/`block_comment` node
/// carrying tree-sitter's `inner` field, the document-level documentation form.
fn is_inner_doc_comment(node: Node) -> bool {
    matches!(node.kind(), "line_comment" | "block_comment") && node.child_by_field_name("inner").is_some()
}

/// The byte offset just past the header-ending `:` of a Python `def`/`class` node — the anonymous
/// `:` token that is a direct child of the definition node (a `:` inside the parameter list is
/// nested deeper and never a direct child). `None` for a node carrying no such token.
fn python_header_end(node: Node) -> Option<usize> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| !child.is_named() && child.kind() == ":")
        .map(|colon| colon.end_byte())
}

/// The docstring node of a Python declaration or module body: its first statement, when that
/// statement is an expression statement holding a string — plain or implicitly concatenated
/// (adjacent literals concatenate at compile time and still form the docstring). Comments are not
/// statements (a shebang line is a comment), so they are skipped rather than ending the search.
/// A formatted, bytes, or template string is code, not a docstring. `None` for an empty body or
/// one whose first statement is not a bare string expression.
fn python_leading_docstring<'tree>(container: Node<'tree>, source: &str) -> Option<Node<'tree>> {
    let mut cursor = container.walk();
    let first = container
        .named_children(&mut cursor)
        .find(|child| child.kind() != "comment")?;
    if first.kind() != "expression_statement" {
        return None;
    }
    let mut inner_cursor = first.walk();
    let inner = first.named_children(&mut inner_cursor).next()?;
    is_python_text_string(inner, source).then_some(inner)
}

/// Whether `node` is a string literal that evaluates to text: every part's prefix is made of the
/// raw and unicode prefix letters only.
fn is_python_text_string(node: Node, source: &str) -> bool {
    let mut cursor = node.walk();
    match node.kind() {
        "string" => node
            .named_children(&mut cursor)
            .find(|child| child.kind() == "string_start")
            .and_then(|start| source.get(start.start_byte()..start.end_byte()))
            .is_some_and(|start| {
                start
                    .trim_end_matches(['"', '\''])
                    .chars()
                    .all(|c| matches!(c, 'r' | 'R' | 'u' | 'U'))
            }),
        "concatenated_string" => node
            .named_children(&mut cursor)
            .all(|part| is_python_text_string(part, source)),
        _ => false,
    }
}

/// Whether `node` is the docstring of a Python module, function, or class body. A string opening
/// any other block, such as an `if` or `for` body, is not documentation and stays a literal.
fn is_python_docstring(node: Node, source: &str) -> bool {
    let Some(container) = node.parent().and_then(|statement| statement.parent()) else {
        return false;
    };
    let documented = match container.kind() {
        "module" => true,
        "block" => container
            .parent()
            .is_some_and(|owner| matches!(owner.kind(), "function_definition" | "class_definition")),
        _ => false,
    };
    documented && python_leading_docstring(container, source) == Some(node)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "\
mod net {
    pub struct Client;
    impl Client {
        pub fn connect(&self) {}
    }
    pub fn open() {
        let f = || connect();
    }
}
";

    /// The byte span of the `occurrence`-th (1-based) appearance of `token` in `SRC`.
    fn span_of_token(token: &str, occurrence: usize) -> ByteSpan {
        let abs = SRC.match_indices(token).nth(occurrence - 1).expect("token present").0;
        ByteSpan {
            start: abs,
            end: abs + token.len(),
        }
    }

    #[test]
    fn name_node_containing_finds_identifier() {
        let tree = SyntaxTree::parse(SRC, Language::Rust).unwrap();
        let connect_def = span_of_token("connect", 1);
        let name = tree.name_node_containing(connect_def).unwrap();
        assert_eq!(tree.text_at(name), Some("connect"));
    }

    #[test]
    fn rust_path_first_component_reads_value_and_type_paths() {
        const PATHS: &str = "fn f() {\n    libbin::util::load();\n    let _: libbin::util::Config;\n    \
                             crate::util::load();\n    self::util::load();\n    super::util::load();\n    \
                             ::libbin::util::load();\n    util::load();\n}\n";
        let tree = SyntaxTree::parse(PATHS, Language::Rust).unwrap();
        let first = |token: &str, n: usize| {
            let start = PATHS.match_indices(token).nth(n).unwrap().0;
            let span = ByteSpan {
                start,
                end: start + token.len(),
            };
            tree.rust_path_first_component(span).map(|s| tree.text_at(s).unwrap())
        };
        // `load` occurrences: 0 qualified, 1 crate::, 2 self::, 3 super::, 4 ::libbin::, 5 util::.
        assert_eq!(first("load", 0), Some("libbin"));
        assert_eq!(first("Config", 0), Some("libbin"));
        assert_eq!(first("load", 1), None);
        assert_eq!(first("load", 2), None);
        assert_eq!(first("load", 3), None);
        assert_eq!(first("load", 4), None);
        assert_eq!(first("load", 5), Some("util"));
        // A middle component is the final component of the shorter path before it.
        assert_eq!(first("util", 0), Some("libbin"));
        assert_eq!(first("libbin", 0), None);
    }

    #[test]
    fn enclosing_declarations_skips_closures() {
        let tree = SyntaxTree::parse(SRC, Language::Rust).unwrap();
        // The `connect()` call inside the closure in `open`.
        let call = span_of_token("connect", 2);
        let chain = tree.enclosing_declarations(call.start);
        // Innermost persisted declaration is the function `open`, not the closure.
        assert_eq!(chain.first().map(|d| tree.text_at(d.name_span)), Some(Some("open")));
    }

    #[test]
    fn module_level_offset_has_module_as_outermost() {
        let tree = SyntaxTree::parse(SRC, Language::Rust).unwrap();
        let client_ref = span_of_token("Client", 2); // in `impl Client`
        let chain = tree.enclosing_declarations(client_ref.start);
        // The outermost declaration is the module `net`.
        assert_eq!(chain.last().map(|d| tree.text_at(d.name_span)), Some(Some("net")));
    }

    /// The construct at the first occurrence of `token` in `src`.
    fn construct_at_token(src: &str, token: &str) -> ConstructAt {
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let start = src.find(token).expect("token present");
        tree.construct_at(ByteSpan {
            start,
            end: start + token.len(),
        })
        .expect("construct present")
    }

    // The construct kinds the operator-desugar correspondence dispatches on, one per family.
    #[test]
    fn construct_at_resolves_operator_families() {
        let try_c = construct_at_token("fn f(x: Option<u8>) -> Option<u8> { Some(x?) }\n", "?");
        assert_eq!(try_c.kind, "try_expression");

        let eq = construct_at_token("fn f(a: u8, b: u8) -> bool { a == b }\n", "==");
        assert_eq!(
            (eq.kind.as_str(), eq.operator.as_deref()),
            ("binary_expression", Some("=="))
        );

        let add_assign = construct_at_token("fn f(mut a: u8) { a += 1; }\n", "+=");
        assert_eq!(
            (add_assign.kind.as_str(), add_assign.operator.as_deref()),
            ("compound_assignment_expr", Some("+="))
        );

        let neg = construct_at_token("fn f(a: i8) -> i8 { -a }\n", "-a");
        assert_eq!(
            (neg.kind.as_str(), neg.operator.as_deref()),
            ("unary_expression", Some("-"))
        );

        let index = construct_at_token("fn f(v: &[u8]) -> u8 { v[0] }\n", "[0]");
        assert_eq!(index.kind, "index_expression");

        let call = construct_at_token("fn f(g: fn()) { g(); }\n", "g()");
        assert_eq!(call.kind, "call_expression");

        let for_loop = construct_at_token("fn f(v: Vec<u8>) { for _x in v {} }\n", "for");
        assert_eq!(for_loop.kind, "for_expression");
    }

    // A single-byte span on whitespace beside a sigil resolves to the surrounding expression (the
    // live rust-analyzer adjacency case), while a span on an operand resolves to the operand.
    #[test]
    fn construct_at_whitespace_beside_sigil_is_the_expression() {
        let src = "fn f(a: u8, b: u8) -> u8 { a + b }\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let space_before_plus = src.find(" + ").unwrap(); // the space between `a` and `+`
        let c = tree
            .construct_at(ByteSpan {
                start: space_before_plus,
                end: space_before_plus + 1,
            })
            .unwrap();
        assert_eq!(
            (c.kind.as_str(), c.operator.as_deref()),
            ("binary_expression", Some("+"))
        );

        // A span on the operand `a` itself is the identifier, never the surrounding expression.
        let a_pos = src.find("{ a ").unwrap() + 2;
        let operand = tree
            .construct_at(ByteSpan {
                start: a_pos,
                end: a_pos + 1,
            })
            .unwrap();
        assert_eq!(operand.kind, "identifier");
    }

    // The `crate` path keyword is its own named node kind, distinct from identifiers.
    #[test]
    fn construct_at_crate_keyword() {
        let c = construct_at_token("use crate::thing::Thing;\n", "crate");
        assert_eq!(c.kind, "crate");
    }

    // Each of the six Rust range forms yields its shape at the operator token; a span not on a range
    // operator yields `None`. `..=b` (no start operand) has no unambiguous expression-position parse
    // in the grammar, so it is exercised in pattern position, which `range_shape` reads uniformly
    // with expression position.
    #[test]
    fn range_shape_reads_all_six_shapes() {
        let src = "fn f(a: usize, b: usize) -> usize { let _r1 = a..b; let _r2 = a..; let _r3 = ..b; \
                    let _r4 = ..; let _r5 = a..=b; a }\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let span = |token: &str, occurrence: usize| {
            let abs = src.match_indices(token).nth(occurrence - 1).expect("token present").0;
            ByteSpan {
                start: abs,
                end: abs + token.len(),
            }
        };

        assert_eq!(
            tree.range_shape(span("..", 1)), // a..b
            Some(RangeShape {
                has_start: true,
                has_end: true,
                inclusive: false
            })
        );
        assert_eq!(
            tree.range_shape(span("..", 2)), // a..
            Some(RangeShape {
                has_start: true,
                has_end: false,
                inclusive: false
            })
        );
        assert_eq!(
            tree.range_shape(span("..", 3)), // ..b
            Some(RangeShape {
                has_start: false,
                has_end: true,
                inclusive: false
            })
        );
        assert_eq!(
            tree.range_shape(span("..", 4)), // ..
            Some(RangeShape {
                has_start: false,
                has_end: false,
                inclusive: false
            })
        );
        assert_eq!(
            tree.range_shape(span("..=", 1)), // a..=b
            Some(RangeShape {
                has_start: true,
                has_end: true,
                inclusive: true
            })
        );

        // `..=b` (no start) in pattern position: the only grammar shape that parses it as a range
        // rather than an assignment.
        let pat_src = "fn f(n: i32) -> i32 { match n { ..=3 => 1, _ => 0 } }\n";
        let pat_tree = SyntaxTree::parse(pat_src, Language::Rust).unwrap();
        let pat_pos = pat_src.find("..=3").unwrap();
        assert_eq!(
            pat_tree.range_shape(ByteSpan {
                start: pat_pos,
                end: pat_pos + 3,
            }),
            Some(RangeShape {
                has_start: false,
                has_end: true,
                inclusive: true
            })
        );

        // A span not on a range operator (an operand, or unrelated syntax) yields `None`.
        assert_eq!(tree.range_shape(span("a..b", 1)), None);
        assert_eq!(tree.range_shape(span("fn", 1)), None);
    }

    // A module-declaration name token is recognized; a use-style path segment spelling the same
    // module name, and non-module identifiers, are not.
    #[test]
    fn module_declaration_name_is_distinguished_from_use_style_references() {
        let src = "\
mod sub;
mod inline_mod {
    pub fn f() {}
}
use sub::thing;
fn not_a_mod() {}
";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let span = |token: &str, occurrence: usize| {
            let abs = src.match_indices(token).nth(occurrence - 1).expect("token present").0;
            ByteSpan {
                start: abs,
                end: abs + token.len(),
            }
        };

        // Declaration sites: `mod sub;` and `mod inline_mod { .. }`.
        assert!(tree.is_module_declaration_name(span("sub", 1)), "`mod sub;` name");
        assert!(
            tree.is_module_declaration_name(span("inline_mod", 1)),
            "inline module name"
        );

        // A use-style path segment naming the module is not a declaration site.
        assert!(
            !tree.is_module_declaration_name(span("sub", 2)),
            "`use sub::thing` path segment is not a declaration"
        );

        // A non-module identifier is not a declaration site.
        assert!(!tree.is_module_declaration_name(span("not_a_mod", 1)), "fn name");
    }

    // `Self` is a name node in both type position and path-segment position, and the nearest
    // enclosing impl's self type is readable for the cross-check; a trait body has none.
    #[test]
    fn self_token_is_a_name_node_and_impl_self_type_is_readable() {
        let src = "\
struct A;
impl<T> A {
    fn f() -> Self { Self::g() }
}
trait Tr {
    fn t() -> Self;
}
";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();

        // Both `Self` positions resolve through the name-node path with text `Self`.
        for pos in [src.find("Self").unwrap(), src.find("Self::").unwrap()] {
            let name = tree
                .name_node_containing(ByteSpan {
                    start: pos,
                    end: pos + 4,
                })
                .expect("Self is a name node");
            assert_eq!(tree.text_at(name), Some("Self"));
        }

        // Inside the impl: the self type (verbatim, generics included where written).
        let in_impl = src.find("Self").unwrap();
        assert_eq!(tree.enclosing_impl_self_type(in_impl).as_deref(), Some("A"));

        // Inside the trait body: no impl to cross-check against.
        let in_trait = src.rfind("Self").unwrap();
        assert_eq!(tree.enclosing_impl_self_type(in_trait), None);
    }

    // A tuple-field index (`x.0`) is a name node only in field position; the same digit as a
    // standalone integer literal, or as an array-length operand, is not.
    #[test]
    fn tuple_index_is_name_node_only_in_field_position() {
        let src = "fn f(x: (u8, u8)) -> u8 { x.0 }\nfn g() { let _a = [0; 4]; let _b = 0; }\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let span = |token: &str, occurrence: usize| {
            let abs = src.match_indices(token).nth(occurrence - 1).expect("token present").0;
            ByteSpan {
                start: abs,
                end: abs + token.len(),
            }
        };

        // The `0` in `x.0` is the field child of a `field_expression`: a name node.
        let field_zero = span("x.0", 1);
        let field_zero = ByteSpan {
            start: field_zero.end - 1,
            end: field_zero.end,
        };
        let name = tree
            .name_node_containing(field_zero)
            .expect("tuple field index is a name node");
        assert_eq!(tree.text_at(name), Some("0"));

        // The array-length `4` in `[0; 4]` is an integer literal outside field position: not a name
        // node.
        assert_eq!(tree.name_node_containing(span("4]", 1)), None);

        // A standalone integer literal (`let _b = 0;`) is not a name node.
        let standalone_zero = span("_b = 0", 1);
        let standalone_zero = ByteSpan {
            start: standalone_zero.end - 1,
            end: standalone_zero.end,
        };
        assert_eq!(tree.name_node_containing(standalone_zero), None);
    }

    const PY_SRC: &str = "\
class Widget:
    def method(self):
        pass

@decorator
def decorated():
    pass

async def async_fn():
    pass

TOP_LEVEL = 1
";

    /// The byte span of the `occurrence`-th (1-based) appearance of `token` in `src`.
    fn py_span_of(src: &str, token: &str, occurrence: usize) -> ByteSpan {
        let abs = src.match_indices(token).nth(occurrence - 1).expect("token present").0;
        ByteSpan {
            start: abs,
            end: abs + token.len(),
        }
    }

    // Every persisted Python declaration enumerates with its kind, name text, and span; a
    // decorated declaration's span is the wrapper's span (decorators included), while its name node
    // is the inner definition's `name` field.
    #[test]
    fn python_declarations_enumerate_with_names_and_spans() {
        let tree = SyntaxTree::parse(PY_SRC, Language::Python).unwrap();
        let decls = tree.all_declarations();

        let class = decls.iter().find(|d| d.node_kind == "class_definition").unwrap();
        assert_eq!(tree.text_at(class.name_span), Some("Widget"));
        assert_eq!(
            tree.text_at(class.full_span),
            Some("class Widget:\n    def method(self):\n        pass")
        );

        let method = decls
            .iter()
            .find(|d| d.node_kind == "function_definition" && tree.text_at(d.name_span) == Some("method"))
            .unwrap();
        assert_eq!(tree.text_at(method.full_span), Some("def method(self):\n        pass"));

        let decorated = decls
            .iter()
            .find(|d| tree.text_at(d.name_span) == Some("decorated"))
            .unwrap();
        assert_eq!(decorated.node_kind, "function_definition");
        // The decorated span includes the decorator line, not just the `def` header.
        let decorated_start = py_span_of(PY_SRC, "@decorator", 1).start;
        assert_eq!(decorated.full_span.start, decorated_start);
        assert_eq!(
            tree.text_at(decorated.full_span),
            Some("@decorator\ndef decorated():\n    pass")
        );

        let async_fn = decls
            .iter()
            .find(|d| tree.text_at(d.name_span) == Some("async_fn"))
            .unwrap();
        assert_eq!(async_fn.node_kind, "function_definition");
        assert_eq!(
            tree.text_at(async_fn.full_span),
            Some("async def async_fn():\n    pass")
        );
    }

    // A position inside a method body encloses [method, class]; a position at a module-level
    // assignment is enclosed by that variable and nothing else (Python's `module` has no name
    // field, so it never appears in the chain — the same "no wrapping declaration" shape as Rust's
    // top level).
    #[test]
    fn python_enclosing_declarations_innermost_first() {
        let tree = SyntaxTree::parse(PY_SRC, Language::Python).unwrap();

        let in_method_body = PY_SRC.find("pass").unwrap();
        let chain = tree.enclosing_declarations(in_method_body);
        let names: Vec<Option<&str>> = chain.iter().map(|d| tree.text_at(d.name_span)).collect();
        assert_eq!(names, vec![Some("method"), Some("Widget")]);

        let at_module_top = PY_SRC.find("TOP_LEVEL").unwrap();
        let chain = tree.enclosing_declarations(at_module_top);
        let names: Vec<Option<&str>> = chain.iter().map(|d| tree.text_at(d.name_span)).collect();
        assert_eq!(names, vec![Some("TOP_LEVEL")]);
        assert_eq!(chain[0].member, Some(MemberKind::ModuleVariable));
    }

    // Only a single-name assignment at module or class scope is a variable declaration: a function
    // or lambda bounds the scope, every other block is transparent, and any target other than one
    // plain name is not a declaration.
    #[test]
    fn python_variable_declarations_follow_python_scoping() {
        const CASES: &[(&str, Option<MemberKind>)] = &[
            ("v = 1\n", Some(MemberKind::ModuleVariable)),
            ("v: int = 1\n", Some(MemberKind::ModuleVariable)),
            ("v: int\n", Some(MemberKind::ModuleVariable)),
            ("class C:\n    v = 1\n", Some(MemberKind::ClassVariable)),
            (
                "class C:\n    class D:\n        v = 1\n",
                Some(MemberKind::ClassVariable),
            ),
            ("if c:\n    v = 1\n", Some(MemberKind::ModuleVariable)),
            (
                "try:\n    pass\nexcept E:\n    v = 1\n",
                Some(MemberKind::ModuleVariable),
            ),
            ("with c:\n    v = 1\n", Some(MemberKind::ModuleVariable)),
            ("for i in c:\n    v = 1\n", Some(MemberKind::ModuleVariable)),
            ("while c:\n    v = 1\n", Some(MemberKind::ModuleVariable)),
            (
                "match c:\n    case _:\n        v = 1\n",
                Some(MemberKind::ModuleVariable),
            ),
            ("class C:\n    if c:\n        v = 1\n", Some(MemberKind::ClassVariable)),
            ("def f():\n    v = 1\n", None),
            ("def f():\n    if c:\n        v = 1\n", None),
            ("class C:\n    def f(self):\n        v = 1\n", None),
            (
                "class C:\n    def f(self):\n        class D:\n            v = 1\n",
                Some(MemberKind::ClassVariable),
            ),
            ("a, b = 1, 2\n", None),
            ("[a, b] = 1, 2\n", None),
            ("o.v = 1\n", None),
            ("o[0] = 1\n", None),
            ("a = b = 1\n", None),
            ("v += 1\n", None),
        ];
        for (src, expected) in CASES {
            let tree = SyntaxTree::parse(src, Language::Python).unwrap();
            let found = tree
                .all_declarations()
                .into_iter()
                .find(|d| d.node_kind == "expression_statement")
                .and_then(|d| d.member);
            assert_eq!(found, *expected, "{src:?}");
        }
    }

    // A span inside an identifier resolves to that identifier's own span; a span on a keyword (not
    // an identifier-kind node in the Python grammar) resolves to nothing.
    #[test]
    fn python_name_node_containment() {
        let tree = SyntaxTree::parse(PY_SRC, Language::Python).unwrap();

        let widget_span = py_span_of(PY_SRC, "Widget", 1);
        let name = tree.name_node_containing(widget_span).unwrap();
        assert_eq!(tree.text_at(name), Some("Widget"));

        let class_keyword = py_span_of(PY_SRC, "class", 1);
        assert_eq!(tree.name_node_containing(class_keyword), None);
    }

    // Both Python alias forms yield their declared bindings with correct target/alias spans; a plain
    // `import x` (no `as` clause) yields none.
    #[test]
    fn python_alias_bindings_enumerate() {
        let src = "import a.b as c\nfrom m import n as c2\nimport x\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        let bindings = tree.alias_bindings();
        assert_eq!(
            bindings.len(),
            2,
            "only the two `as`-aliased imports bind: {bindings:?}"
        );

        let dotted_target = py_span_of(src, "a.b", 1);
        let dotted_alias = py_span_of(src, "c", 1);
        let dotted_binding = py_span_of(src, "a.b as c", 1);
        assert!(
            bindings.iter().any(|b| b.target_token_span == dotted_target
                && b.alias_name_span == dotted_alias
                && b.binding_span == dotted_binding),
            "`import a.b as c` binds alias `c` to target `a.b` across binding span `a.b as c`: {bindings:?}"
        );

        let from_target = py_span_of(src, "n", 1);
        let from_alias = py_span_of(src, "c2", 1);
        let from_binding = py_span_of(src, "n as c2", 1);
        assert!(
            bindings.iter().any(|b| b.target_token_span == from_target
                && b.alias_name_span == from_alias
                && b.binding_span == from_binding),
            "`from m import n as c2` binds alias `c2` to target `n` across binding span `n as c2`: {bindings:?}"
        );
    }

    // Each relative import form yields its dots, module components, and imported names (aliases
    // dropped); absolute imports and nested statements are handled.
    #[test]
    fn python_relative_imports_enumerate() {
        let src = "from .shapes import W\nfrom . import (a, b as c)\nfrom ..x.y import *\nfrom m import n\nimport o\n\
                   def f():\n    from ... import z\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        let mut imports = tree.relative_imports();
        imports.sort_by_key(|i| (i.dots, i.module.clone()));
        let expected = |dots: usize, module: &[&str], names: &[&str]| {
            (
                dots,
                module.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                names.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            imports
                .iter()
                .map(|i| (i.dots, i.module.clone(), i.names.clone()))
                .collect::<Vec<_>>(),
            vec![
                expected(1, &[], &["a", "b"]),
                expected(1, &["shapes"], &["W"]),
                expected(2, &["x", "y"], &[]),
                expected(3, &[], &["z"]),
            ]
        );
    }

    // A relative import carries the byte span of its whole statement.
    #[test]
    fn python_relative_import_spans_cover_the_statement() {
        let src = "x = 1\nfrom .shapes import W\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        let imports = tree.relative_imports();
        assert_eq!(imports.len(), 1);
        assert_eq!(
            &src[imports[0].span.start..imports[0].span.end],
            "from .shapes import W"
        );
    }

    // Both Rust `use ... as` forms (bare and `pub`) yield their declared bindings; a plain `use a::b;`
    // (no `as` clause) yields none.
    #[test]
    fn rust_use_as_bindings_enumerate() {
        let src = "use alpha::beta as gamma;\npub use delta as epsilon;\nuse alpha::beta;\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let bindings = tree.alias_bindings();
        assert_eq!(bindings.len(), 2, "only the two `as`-aliased uses bind: {bindings:?}");

        let span = |token: &str, occurrence: usize| {
            let abs = src.match_indices(token).nth(occurrence - 1).expect("token present").0;
            ByteSpan {
                start: abs,
                end: abs + token.len(),
            }
        };

        let scoped_target = span("beta", 1); // the `beta` in `alpha::beta as gamma`
        let scoped_alias = span("gamma", 1);
        let scoped_binding = span("alpha::beta as gamma", 1);
        assert!(
            bindings.iter().any(|b| b.target_token_span == scoped_target
                && b.alias_name_span == scoped_alias
                && b.binding_span == scoped_binding),
            "`use alpha::beta as gamma;` binds alias `gamma` to the terminal segment `beta` across the whole \
             clause: {bindings:?}"
        );

        let bare_target = span("delta", 1);
        let bare_alias = span("epsilon", 1);
        let bare_binding = span("delta as epsilon", 1);
        assert!(
            bindings.iter().any(|b| b.target_token_span == bare_target
                && b.alias_name_span == bare_alias
                && b.binding_span == bare_binding),
            "`pub use delta as epsilon;` binds alias `epsilon` to target `delta` across the whole clause: \
             {bindings:?}"
        );
    }

    // A `self` token inside a use-list resolves to the terminal segment of its nearest enclosing use
    // path, at any nesting depth; a method's `self` parameter is not inside a use-list and yields
    // `None`.
    #[test]
    fn use_list_self_resolves_enclosing_path_terminal() {
        let src = "use a::walk::{self, x};\nuse a::{b::{self}};\nstruct S; impl S { fn f(self) {} }\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let span = |token: &str, occurrence: usize| {
            let abs = src.match_indices(token).nth(occurrence - 1).expect("token present").0;
            ByteSpan {
                start: abs,
                end: abs + token.len(),
            }
        };

        // `use a::walk::{self, x};` — `self` resolves to the enclosing path's terminal segment `walk`.
        let walk_self = span("self", 1);
        let resolved = tree.use_list_self_context(walk_self).expect("use-list self resolves");
        assert_eq!(tree.text_at(resolved), Some("walk"));

        // `use a::{b::{self}};` — nested use-list, terminal segment `b`.
        let nested_self = span("self", 2);
        let resolved = tree
            .use_list_self_context(nested_self)
            .expect("nested use-list self resolves");
        assert_eq!(tree.text_at(resolved), Some("b"));

        // A method's `self` parameter is not inside a use-list.
        let param_self = span("self", 3);
        assert_eq!(tree.use_list_self_context(param_self), None);

        // An aliased self-import resolves through its `use_as_clause` to the same path terminal.
        let aliased_src = "use a::walk::{self as w};\n";
        let aliased_tree = SyntaxTree::parse(aliased_src, Language::Rust).unwrap();
        let aliased_self = ByteSpan {
            start: aliased_src.find("self").unwrap(),
            end: aliased_src.find("self").unwrap() + 4,
        };
        let resolved = aliased_tree
            .use_list_self_context(aliased_self)
            .expect("aliased use-list self resolves");
        assert_eq!(aliased_tree.text_at(resolved), Some("walk"));

        // Path-start `self::` (no use-list) is not a use-list self context.
        let path_start_src = "use self::x;\n";
        let path_start_tree = SyntaxTree::parse(path_start_src, Language::Rust).unwrap();
        let path_start_self = ByteSpan {
            start: path_start_src.find("self").unwrap(),
            end: path_start_src.find("self").unwrap() + 4,
        };
        assert_eq!(path_start_tree.use_list_self_context(path_start_self), None);
    }

    // A `super` token's chain depth is 1 plus the number of `super` segments preceding it in the same
    // path; a span off a `super` token yields `None`.
    #[test]
    fn super_chain_depth_counts_position() {
        let src = "use super::x;\nuse super::super::y;\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let span = |token: &str, occurrence: usize| {
            let abs = src.match_indices(token).nth(occurrence - 1).expect("token present").0;
            ByteSpan {
                start: abs,
                end: abs + token.len(),
            }
        };

        // `use super::x;` — the single `super` is the first segment: depth 1.
        assert_eq!(tree.super_chain_depth(span("super", 1)), Some(1));

        // `use super::super::y;` — the first `super` is depth 1, the second is depth 2.
        assert_eq!(tree.super_chain_depth(span("super", 2)), Some(1));
        assert_eq!(tree.super_chain_depth(span("super", 3)), Some(2));

        // A span not on a `super` token yields `None`.
        assert_eq!(tree.super_chain_depth(span("x", 1)), None);
    }

    // A path-start `self` (the leading segment of a `self::…` path) is recognized in use and
    // expression position; receiver, parameter, and use-list shapes are not path-start.
    #[test]
    fn path_start_self_recognized_only_at_path_start() {
        let src = "use self::x;\nfn f(&self) { self.a; self::h(); }\nuse a::{self};\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let span = |occurrence: usize| {
            let abs = src.match_indices("self").nth(occurrence - 1).expect("token present").0;
            ByteSpan {
                start: abs,
                end: abs + 4,
            }
        };

        // `use self::x;` and the expression path `self::h()` are path-start.
        assert!(tree.path_start_self(span(1)));
        assert!(tree.path_start_self(span(4)));

        // A method parameter, a receiver, and a use-list `self` are not.
        assert!(!tree.path_start_self(span(2)));
        assert!(!tree.path_start_self(span(3)));
        assert!(!tree.path_start_self(span(5)));
    }

    // The chain at a prefix token inside a multi-segment dotted construct contains every enclosing
    // dotted span, innermost first; a bare identifier outside any dotted construct yields an empty
    // chain.
    #[test]
    fn python_dotted_construct_chain_at_token() {
        let src = "h2.connection.H2Connection(1)\nx\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();

        let h2_token = py_span_of(src, "h2", 1);
        let chain = tree.enclosing_dotted_constructs(h2_token);
        let texts: Vec<Option<&str>> = chain.iter().map(|s| tree.text_at(*s)).collect();
        assert!(
            texts.contains(&Some("h2.connection")),
            "chain contains the inner dotted span: {texts:?}"
        );
        assert!(
            texts.contains(&Some("h2.connection.H2Connection")),
            "chain contains the wider dotted span: {texts:?}"
        );
        assert_eq!(
            texts.first().copied(),
            Some(Some("h2.connection")),
            "innermost enclosing construct comes first: {texts:?}"
        );

        let bare = py_span_of(src, "x", 1);
        assert_eq!(
            tree.enclosing_dotted_constructs(bare),
            Vec::new(),
            "a bare identifier outside any dotted construct has no enclosing chain"
        );
    }

    /// The declaration named `name` in `tree`'s declarations.
    fn decl_named(tree: &SyntaxTree, name: &str) -> SyntaxDeclaration {
        tree.all_declarations()
            .into_iter()
            .find(|d| tree.text_at(d.name_span) == Some(name))
            .unwrap_or_else(|| panic!("declaration named {name} not found"))
    }

    // A documented Rust function's signature is the header without its body; its interface carries
    // the doc comment and the signature, and never the body.
    #[test]
    fn documented_rust_function_signature_excludes_body_interface_carries_doc() {
        let src = "/// Connects to the peer.\npub fn connect(x: u8) -> u8 {\n    x\n}\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let tiers = tree.declaration_tiers(&decl_named(&tree, "connect"));
        assert_eq!(tiers.signature, "pub fn connect(x: u8) -> u8");
        assert!(
            !tiers.signature.contains('\n'),
            "signature excludes the body: {tiers:?}"
        );
        assert_eq!(
            tiers.interface,
            "/// Connects to the peer.\npub fn connect(x: u8) -> u8"
        );
        assert!(
            !tiers.interface.contains("    x"),
            "interface excludes the body: {tiers:?}"
        );
    }

    // Rust items with no body distinct from their declaration form — type aliases, a bodiless trait
    // function, a unit struct, and a tuple struct — each take their full declaration text as their
    // signature. A `const` or `static` item's signature ends before its value.
    #[test]
    fn bodyless_rust_items_take_the_full_declaration_as_signature() {
        let cases: &[(&str, &str, &str)] = &[
            ("pub const X: u8 = 1;\n", "X", "pub const X: u8"),
            ("pub static X: u8 = 1;\n", "X", "pub static X: u8"),
            ("pub type X = u8;\n", "X", "pub type X = u8;"),
            ("pub trait T { fn f(&self); }\n", "f", "fn f(&self);"),
            ("pub struct Unit;\n", "Unit", "pub struct Unit;"),
            ("pub struct Tuple(u8, u8);\n", "Tuple", "pub struct Tuple(u8, u8);"),
        ];
        for (src, name, expected_signature) in cases {
            let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
            let tiers = tree.declaration_tiers(&decl_named(&tree, name));
            assert_eq!(tiers.signature, *expected_signature, "source: {src}");
            assert_eq!(tiers.interface, tiers.signature, "no documentation: {src}");
        }
    }

    // A struct, enum, and trait header each cut at their `{`; a generic parameter and where-clause
    // (which precede the body) stay in the signature.
    #[test]
    fn struct_enum_trait_headers_cut_at_body_generics_and_where_clause_stay() {
        let struct_src = "pub struct S<T: Clone> where T: Sized { x: T }\n";
        let tree = SyntaxTree::parse(struct_src, Language::Rust).unwrap();
        let tiers = tree.declaration_tiers(&decl_named(&tree, "S"));
        assert_eq!(tiers.signature, "pub struct S<T: Clone> where T: Sized");

        let enum_src = "pub enum E { A, B }\n";
        let tree = SyntaxTree::parse(enum_src, Language::Rust).unwrap();
        let tiers = tree.declaration_tiers(&decl_named(&tree, "E"));
        assert_eq!(tiers.signature, "pub enum E");

        let trait_src = "pub trait Tr { fn f(&self) {} }\n";
        let tree = SyntaxTree::parse(trait_src, Language::Rust).unwrap();
        let tiers = tree.declaration_tiers(&decl_named(&tree, "Tr"));
        assert_eq!(tiers.signature, "pub trait Tr");
    }

    // A `#[derive(...)]` attribute sitting between a doc comment and the item does not break the
    // doc run's association: the interface still carries the doc comment.
    #[test]
    fn doc_run_tolerates_an_interleaved_attribute() {
        let src = "/// doc\n#[derive(Debug)]\npub struct S { x: u8 }\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let tiers = tree.declaration_tiers(&decl_named(&tree, "S"));
        assert_eq!(tiers.signature, "#[derive(Debug)]\npub struct S");
        assert_eq!(tiers.interface, "/// doc\n#[derive(Debug)]\npub struct S");
    }

    // A document opening with a `//!` run reports it as module documentation; a document with no
    // leading inner doc comments reports none.
    #[test]
    fn rust_module_documentation_is_the_leading_inner_doc_run() {
        let src = "//! module docs\n//! more\nfn f() {}\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        assert_eq!(
            tree.module_documentation().as_deref(),
            Some("//! module docs\n//! more\n")
        );

        let no_docs = SyntaxTree::parse("fn f() {}\n", Language::Rust).unwrap();
        assert_eq!(no_docs.module_documentation(), None);
    }

    // A decorated Python function with a multi-line parameter list has a signature spanning the
    // decorator through the header-ending `:`; its docstring extends the interface past the header.
    #[test]
    fn python_function_signature_and_interface_with_decorator_and_docstring() {
        let src = "@dec\ndef f(x,\n     y):\n    \"\"\"doc here\"\"\"\n    pass\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        let tiers = tree.declaration_tiers(&decl_named(&tree, "f"));
        assert_eq!(tiers.signature, "@dec\ndef f(x,\n     y):");
        assert_eq!(tiers.interface, "@dec\ndef f(x,\n     y):\n    \"\"\"doc here\"\"\"");
    }

    // A Python class's docstring extends its interface past the header; the module's own docstring is
    // readable as the document-level documentation.
    #[test]
    fn python_class_docstring_and_module_docstring() {
        let src = "class C:\n    \"\"\"class doc\"\"\"\n    pass\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        let tiers = tree.declaration_tiers(&decl_named(&tree, "C"));
        assert_eq!(tiers.signature, "class C:");
        assert_eq!(tiers.interface, "class C:\n    \"\"\"class doc\"\"\"");

        let module_src = "\"\"\"module doc\"\"\"\nx = 1\n";
        let module_tree = SyntaxTree::parse(module_src, Language::Python).unwrap();
        assert_eq!(
            module_tree.module_documentation().as_deref(),
            Some("\"\"\"module doc\"\"\"")
        );
    }

    // A symbol with no documentation of its own has an interface tier equal to its signature, in both
    // languages.
    #[test]
    fn undocumented_item_interface_equals_signature() {
        let rust_tree = SyntaxTree::parse("pub fn undocumented() {}\n", Language::Rust).unwrap();
        let rust_tiers = rust_tree.declaration_tiers(&decl_named(&rust_tree, "undocumented"));
        assert_eq!(rust_tiers.interface, rust_tiers.signature);

        let py_tree = SyntaxTree::parse("def undoc():\n    pass\n", Language::Python).unwrap();
        let py_tiers = py_tree.declaration_tiers(&decl_named(&py_tree, "undoc"));
        assert_eq!(py_tiers.interface, py_tiers.signature);
    }

    // A declaration whose kind carries no extraction rule — and whose spans do not correspond to any
    // real node in the tree — degrades to signature = interface = the full declaration text, never a
    // panic.
    #[test]
    fn unrecognized_declaration_kind_degrades_without_panicking() {
        let src = "pub fn f() {}\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let fabricated = SyntaxDeclaration {
            node_kind: "not_a_real_node_kind".to_string(),
            name_span: ByteSpan { start: 3, end: 4 },
            full_span: ByteSpan {
                start: 0,
                end: src.len(),
            },
            member: None,
        };
        let tiers = tree.declaration_tiers(&fabricated);
        assert_eq!(tiers.signature, src);
        assert_eq!(tiers.interface, tiers.signature);
        assert_eq!(tiers.header_end, fabricated.full_span.end);

        // Spans reaching past the end of the source degrade the same way, without panicking.
        let out_of_bounds = SyntaxDeclaration {
            node_kind: "not_a_real_node_kind".to_string(),
            name_span: ByteSpan {
                start: src.len() + 100,
                end: src.len() + 200,
            },
            full_span: ByteSpan {
                start: src.len() + 100,
                end: src.len() + 200,
            },
            member: None,
        };
        let tiers = tree.declaration_tiers(&out_of_bounds);
        assert_eq!(tiers.signature, "");
        assert_eq!(tiers.interface, "");
    }

    // A shebang line is a comment, not a statement, so a module docstring beneath it is still the
    // module documentation.
    #[test]
    fn python_module_docstring_survives_a_shebang_line() {
        let src = "#!/usr/bin/env python\n\"\"\"module doc\"\"\"\nx = 1\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        assert_eq!(tree.module_documentation().as_deref(), Some("\"\"\"module doc\"\"\""));
    }

    // A comment above a function's docstring is not a statement, so the docstring beneath it still
    // extends the interface; the interface slice keeps the source order (comment included).
    #[test]
    fn python_docstring_survives_a_leading_comment() {
        let src = "def f():\n    # note\n    \"\"\"doc\"\"\"\n    pass\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        let tiers = tree.declaration_tiers(&decl_named(&tree, "f"));
        assert_eq!(tiers.signature, "def f():");
        assert_eq!(tiers.interface, "def f():\n    # note\n    \"\"\"doc\"\"\"");
    }

    // Adjacent string literals concatenate at compile time and still form the docstring.
    #[test]
    fn python_concatenated_string_is_a_docstring() {
        let src = "def f():\n    \"part one \" \"part two\"\n    pass\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        let tiers = tree.declaration_tiers(&decl_named(&tree, "f"));
        assert_eq!(tiers.interface, "def f():\n    \"part one \" \"part two\"");

        let module_src = "\"mod one \" \"mod two\"\nx = 1\n";
        let module_tree = SyntaxTree::parse(module_src, Language::Python).unwrap();
        assert_eq!(
            module_tree.module_documentation().as_deref(),
            Some("\"mod one \" \"mod two\"")
        );
    }

    /// `(name, receiver text)` of every call in `source`, sorted by position.
    fn call_pairs(source: &str, language: Language) -> Vec<(String, Option<String>)> {
        let tree = SyntaxTree::parse(source, language).unwrap();
        let mut calls = tree.calls();
        calls.sort_by_key(|call| call.name_span.start);
        calls
            .into_iter()
            .map(|call| {
                assert_eq!(tree.text_at(call.name_span), Some(call.name.as_str()));
                (
                    call.name,
                    call.receiver_span.map(|s| tree.text_at(s).unwrap().to_string()),
                )
            })
            .collect()
    }

    fn pair(name: &str, receiver: Option<&str>) -> (String, Option<String>) {
        (name.to_string(), receiver.map(str::to_string))
    }

    #[test]
    fn python_calls_name_the_callee_and_its_receiver() {
        let src = "@app.route('/')\ndef f():\n    plain()\n    obj.method()\n    make().chained()\n    table[0]()\n    (f)()\n";
        assert_eq!(
            call_pairs(src, Language::Python),
            vec![
                pair("route", Some("app")),
                pair("plain", None),
                pair("method", Some("obj")),
                pair("make", None),
                pair("chained", Some("make()")),
            ]
        );
    }

    #[test]
    fn rust_calls_name_the_callee_and_its_receiver() {
        let src = "fn f() {\n    plain();\n    obj.method();\n    util::load();\n    Vec::<u8>::new();\n    \
                   parse::<u8>();\n    items.iter().collect::<Vec<u8>>();\n    ::root();\n    println!(\"{}\", inner());\n    (|| 1)();\n}\n";
        assert_eq!(
            call_pairs(src, Language::Rust),
            vec![
                pair("plain", None),
                pair("method", Some("obj")),
                pair("load", Some("util")),
                pair("new", Some("Vec::<u8>")),
                pair("parse", None),
                pair("iter", Some("items")),
                pair("collect", Some("items.iter()")),
                pair("root", None),
            ]
        );
    }

    /// The source text of each span, in order.
    fn texts<'a>(src: &'a str, spans: &[ByteSpan]) -> Vec<&'a str> {
        spans.iter().map(|s| &src[s.start..s.end]).collect()
    }

    #[test]
    fn trait_impl_reports_only_functions_declared_directly_in_the_body() {
        let src = "impl Tr for Widget {\n    const N: u8 = 1;\n    fn a(&self) {}\n    helper!();\n    fn b(&self) {\n        \
                   fn inner() {}\n    }\n}\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let impls = tree.trait_impls();
        assert_eq!(impls.len(), 1);
        assert_eq!(texts(src, &impls[0].function_name_spans), vec!["a", "b"]);
        assert_eq!(texts(src, &[impls[0].type_name_span.unwrap()]), vec!["Widget"]);
    }

    #[test]
    fn trait_impl_reports_blanket_reference_and_tuple_self_types() {
        let src = "impl<T: Display> Tr for T {\n    fn f(&self) {}\n}\nimpl Tr for &Widget {\n    fn g(&self) {}\n}\n\
                   impl Tr for (u8, u8) {\n    fn h(&self) {}\n}\nimpl Widget {\n    fn inherent() {}\n}\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let mut impls = tree.trait_impls();
        impls.sort_by_key(|i| i.trait_name_span.start);
        let summary: Vec<(Option<&str>, Vec<&str>)> = impls
            .iter()
            .map(|i| {
                (
                    i.type_name_span.map(|s| &src[s.start..s.end]),
                    texts(src, &i.function_name_spans),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![(Some("T"), vec!["f"]), (None, vec!["g"]), (None, vec!["h"])]
        );
    }

    #[test]
    fn class_bases_report_names_bound_directly_in_the_class_body() {
        let src = "class C(Base):\n    def plain(self): ...\n    @deco\n    def decorated(self): ...\n    \
                   @property\n    def size(self): ...\n    @size.setter\n    def size(self, v): ...\n    \
                   attr = 1\n    annotated: int = 2\n    bare: object\n    class Nested: ...\n    \
                   def method(self):\n        def inner(): ...\n        local = 1\n    \
                   a, b = 1, 2\n    self.x = 3\n    import os.path\n    from m import n as alias, other\n    \
                   if cond:\n        guarded = 1\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        let classes = tree.class_bases();
        assert_eq!(classes.len(), 2);
        let class = classes
            .iter()
            .find(|c| &src[c.class_name_span.start..c.class_name_span.end] == "C")
            .unwrap();
        let bindings: Vec<(&str, ClassBindingKind)> =
            class.bindings.iter().map(|b| (b.name.as_str(), b.kind)).collect();
        use ClassBindingKind::{Function, Other};
        assert_eq!(
            bindings,
            vec![
                ("plain", Function),
                ("decorated", Function),
                ("size", Function),
                ("size", Function),
                ("attr", Other),
                ("annotated", Other),
                ("Nested", Other),
                ("method", Function),
                ("a", Other),
                ("b", Other),
                ("os", Other),
                ("alias", Other),
                ("other", Other),
                ("guarded", Other),
            ]
        );
        for b in &class.bindings {
            assert_eq!(&src[b.name_span.start..b.name_span.end], b.name);
        }
    }

    #[test]
    fn class_bases_report_every_name_of_a_chained_assignment() {
        let src = "class C:\n    a = b = 1\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        let classes = tree.class_bases();
        let names: Vec<&str> = classes[0].bindings.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b"]);
    }

    #[test]
    fn class_bases_report_names_bound_in_every_clause_of_a_compound_statement() {
        let src = "class C:\n    if c:\n        in_if = 1\n    elif d:\n        in_elif = 1\n    else:\n        in_else = 1\n    \
                   try:\n        in_try = 1\n    except E:\n        in_except = 1\n    finally:\n        in_finally = 1\n    \
                   try:\n        in_group_try = 1\n    except* E:\n        in_group_except = 1\n";
        let tree = SyntaxTree::parse(src, Language::Python).unwrap();
        let classes = tree.class_bases();
        let names: Vec<&str> = classes[0].bindings.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "in_if",
                "in_elif",
                "in_else",
                "in_try",
                "in_except",
                "in_finally",
                "in_group_try",
                "in_group_except",
            ]
        );
    }

    /// The span of the `occurrence`-th (1-based) appearance of `token` in `src`.
    fn span_in(src: &str, token: &str, occurrence: usize) -> ByteSpan {
        let abs = src.match_indices(token).nth(occurrence - 1).expect("token present").0;
        ByteSpan {
            start: abs,
            end: abs + token.len(),
        }
    }

    /// The first byte of `span`.
    fn one_byte(span: ByteSpan) -> ByteSpan {
        ByteSpan {
            start: span.start,
            end: span.start + 1,
        }
    }

    // The children of a multi-statement span are each reported, in source order.
    #[test]
    fn child_spans_within_reports_each_statement_of_a_block() {
        let src = "fn f() {\n    let a = 1;\n    let b = 2;\n}\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let block = ByteSpan {
            start: src.find('{').unwrap(),
            end: src.rfind('}').unwrap() + 1,
        };
        assert_eq!(
            texts(src, &tree.child_spans_within(block)),
            ["let a = 1;", "let b = 2;"]
        );
    }

    // An inline module's file request names its enclosing inline modules; a top-level declaration
    // names none.
    #[test]
    fn module_file_request_records_inline_parents() {
        let src = "mod outer { mod util; }\nmod top;\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let nested = tree.module_file_request(span_in(src, "util", 1)).unwrap();
        assert_eq!(nested.name, "util");
        assert_eq!(nested.inline_parents, ["outer"]);
        let top = tree.module_file_request(span_in(src, "top", 1)).unwrap();
        assert!(top.inline_parents.is_empty());
    }

    // A `self` renamed inside a use list is the list's `self`, not a path-start `self`.
    #[test]
    fn path_start_self_rejects_renamed_use_list_self() {
        let src = "use self::x;\nuse a::{self as w};\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        assert!(tree.path_start_self(span_in(src, "self", 1)));
        assert!(!tree.path_start_self(span_in(src, "self", 2)));
    }

    // Interleaved inner attributes stay inside the module documentation; a plain comment or an
    // item ends it.
    #[test]
    fn module_documentation_spans_inner_attributes_and_ends_at_other_nodes() {
        let doc = |src: &str| SyntaxTree::parse(src, Language::Rust).unwrap().module_documentation();
        assert_eq!(
            doc("//! a\n#![allow(unused)]\n//! b\nfn f() {}\n").as_deref(),
            Some("//! a\n#![allow(unused)]\n//! b\n")
        );
        assert_eq!(doc("//! a\n// plain\n//! b\nfn f() {}\n").as_deref(), Some("//! a\n"));
        assert_eq!(doc("//! a\nfn f() {}\n//! b\n").as_deref(), Some("//! a\n"));
    }

    // A leading plain comment (a licence header) is not module documentation.
    #[test]
    fn leading_plain_comment_is_not_module_documentation() {
        let tree = SyntaxTree::parse("// Copyright 2026\nfn f() {}\n", Language::Rust).unwrap();
        assert_eq!(tree.module_documentation(), None);
    }

    // A plain comment above an item stays out of its interface; an outer doc comment is in it.
    #[test]
    fn plain_comment_above_an_item_is_not_its_documentation() {
        let plain = SyntaxTree::parse("// helper note\nfn f() {}\n", Language::Rust).unwrap();
        let tiers = plain.declaration_tiers(&decl_named(&plain, "f"));
        assert_eq!(tiers.interface, "fn f()");

        let doc = SyntaxTree::parse("/// doc\nfn f() {}\n", Language::Rust).unwrap();
        let tiers = doc.declaration_tiers(&decl_named(&doc, "f"));
        assert_eq!(tiers.interface, "/// doc\nfn f()");
    }

    // A plain comment between an attribute and its item does not end the attribute run.
    #[test]
    fn attributes_apply_across_an_interleaved_comment() {
        let gated = SyntaxTree::parse("#[cfg(test)]\n// helpers\nmod tests {}\n", Language::Rust).unwrap();
        assert_eq!(gated.cfg_test_modules().len(), 1);

        let src = "#[path = \"x.rs\"]\n// note\nmod m;\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        let request = tree.module_file_request(one_byte(span_in(src, "m;", 1))).unwrap();
        assert_eq!(request.path_attribute.as_deref(), Some("x.rs"));
    }

    // `&` is data punctuation for Rust (a table of borrowed rows stays one data stretch) and an
    // operator for Python.
    #[test]
    fn ampersand_is_data_punctuation_only_in_rust() {
        let amps = |src: &str, language: Language| -> Vec<bool> {
            let tree = SyntaxTree::parse(src, language).unwrap();
            let all = ByteSpan {
                start: 0,
                end: src.len(),
            };
            tree.spelled_tokens(all)
                .iter()
                .filter(|t| t.text == "&")
                .map(|t| t.data)
                .collect()
        };
        let rust = "fn f() { let t = &[&[\"a\", \"b\"], &[\"c\"]]; }\n";
        assert_eq!(amps(rust, Language::Rust), [true, true, true]);
        assert_eq!(amps("def f(a, b):\n    return a & b\n", Language::Python), [false]);
    }

    // An integer literal is a name node only as a tuple-field index: not as a field initializer's
    // field, and not as a receiver.
    #[test]
    fn integer_literal_is_a_name_node_only_as_a_tuple_field_index() {
        let src = "fn f(x: (u8, u8)) { let _ = S { 1: 2 }; let _ = 2.pow(3); let _ = x.0; }\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        assert_eq!(tree.name_node_containing(one_byte(span_in(src, "1:", 1))), None);
        assert_eq!(tree.name_node_containing(one_byte(span_in(src, "2.pow", 1))), None);
        let index = tree.name_node_containing(one_byte(span_in(src, "0;", 1))).unwrap();
        assert_eq!(tree.text_at(index), Some("0"));
    }

    // Every `super` in a chain has its own depth, however long the chain.
    #[test]
    fn super_chain_depth_counts_a_third_super() {
        let src = "use super::super::super::x;\n";
        let tree = SyntaxTree::parse(src, Language::Rust).unwrap();
        assert_eq!(tree.super_chain_depth(span_in(src, "super", 1)), Some(1));
        assert_eq!(tree.super_chain_depth(span_in(src, "super", 2)), Some(2));
        assert_eq!(tree.super_chain_depth(span_in(src, "super", 3)), Some(3));
    }
}
