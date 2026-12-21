//! K1 step 3: ECMAScript 2022 strict-Script pre-parse of the body, without execution.
//! Rejects what can be decided statically; anything undecidable is left to the runtime
//! guards (K3/K4). Offsets returned are byte offsets into the body text.

pub mod author;

use cs_contract::package::BodyCheck;
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};

/// Globals both platforms guarantee (K1 step 3). `undefined`, `NaN`, `Infinity` are the
/// usual literals; Error types are the ECMAScript native errors.
pub const ALLOWED_GLOBALS: &[&str] = &[
    "Object", "Array", "String", "Number", "Boolean", "Math", "JSON", "RegExp", "Promise",
    "Error", "TypeError", "RangeError", "SyntaxError", "ReferenceError", "EvalError", "URIError",
    "AggregateError", "undefined", "NaN", "Infinity",
];

/// Property names that are statically refused wherever they appear as a non-computed member:
/// locale-dependent interfaces, the clock-free Math, and the code-construction escape hatches.
pub const FORBIDDEN_MEMBERS: &[&str] = &[
    "toLocaleString", "toLocaleDateString", "toLocaleTimeString", "toLocaleUpperCase",
    "toLocaleLowerCase", "localeCompare", "constructor", "__proto__", "__defineGetter__",
    "__defineSetter__", "__lookupGetter__", "__lookupSetter__",
];

const PREFIX: &str = "\"use strict\";\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation { pub offset: usize, pub rule: &'static str }

pub fn check(body: &str) -> Result<(), Violation> {
    let src = format!("{PREFIX}{body}");
    let shift = |o: u32| (o as usize).saturating_sub(PREFIX.len());
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, &src, SourceType::script()).parse();
    if let Some(e) = ret.errors.first() {
        let off = e.labels.as_ref().and_then(|l| l.first()).map(|l| l.offset()).unwrap_or(PREFIX.len());
        return Err(Violation { offset: off.saturating_sub(PREFIX.len()), rule: "syntax" });
    }
    let program = ret.program;
    let sem = SemanticBuilder::new().with_check_syntax_error(true).build(&program);
    if let Some(e) = sem.errors.first() {
        let off = e.labels.as_ref().and_then(|l| l.first()).map(|l| l.offset()).unwrap_or(PREFIX.len());
        return Err(Violation { offset: off.saturating_sub(PREFIX.len()), rule: "early-error" });
    }
    // Exactly one top-level declaration: async function run(ctx) { ... }
    if program.body.len() != 1 {
        let s = program.body.get(1).map(|s| s.span().start).unwrap_or(PREFIX.len() as u32);
        return Err(Violation { offset: shift(s), rule: "single-declaration" });
    }
    match &program.body[0] {
        Statement::FunctionDeclaration(f)
            if f.r#async && !f.generator
                && f.id.as_ref().map(|i| i.name.as_str()) == Some("run")
                && f.params.items.len() == 1
                && f.params.rest.is_none()
                && matches!(&f.params.items[0].pattern, BindingPattern::BindingIdentifier(b) if b.name == "ctx") => {}
        other => return Err(Violation { offset: shift(other.span().start), rule: "entry-shape" }),
    }
    let scoping = sem.semantic.scoping();
    let mut v = Checker { scoping, first: None };
    v.visit_program(&program);
    match v.first { Some((o, rule)) => Err(Violation { offset: shift(o), rule }), None => Ok(()) }
}

struct Checker<'s> { scoping: &'s Scoping, first: Option<(u32, &'static str)> }

impl Checker<'_> {
    fn hit(&mut self, at: u32, rule: &'static str) {
        if self.first.map(|(o, _)| at < o).unwrap_or(true) { self.first = Some((at, rule)); }
    }
}

impl<'a> Visit<'a> for Checker<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let unresolved = it.reference_id.get()
            .map(|id| self.scoping.get_reference(id).symbol_id().is_none())
            .unwrap_or(true);
        if unresolved && it.name != "arguments" && !ALLOWED_GLOBALS.contains(&it.name.as_str()) {
            self.hit(it.span.start, "global");
        }
    }
    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        let prop = it.property.name.as_str();
        if FORBIDDEN_MEMBERS.contains(&prop) { self.hit(it.property.span.start, "member"); }
        if prop == "random" {
            if let Expression::Identifier(o) = &it.object { if o.name == "Math" { self.hit(it.property.span.start, "Math.random"); } }
        }
        walk::walk_static_member_expression(self, it);
    }
    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        if let Expression::StringLiteral(s) = &it.expression {
            if FORBIDDEN_MEMBERS.contains(&s.value.as_str()) || (s.value == "random" && matches!(&it.object, Expression::Identifier(o) if o.name == "Math")) {
                self.hit(s.span.start, "member");
            }
        }
        walk::walk_computed_member_expression(self, it);
    }
    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) { self.hit(it.span.start, "import"); }
    fn visit_meta_property(&mut self, it: &MetaProperty<'a>) {
        if it.meta.name == "import" { self.hit(it.span.start, "import"); }
    }
    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        walk::walk_tagged_template_expression(self, it);
    }
}

/// Adapter for the shared import boundary.
pub struct Es2022Strict;
impl BodyCheck for Es2022Strict {
    fn check(&self, body: &str) -> Result<(), usize> { check(body).map_err(|v| v.offset) }
}
