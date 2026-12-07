//! The PHP emitter: lowers the IR into PHP 8.1+ code. The builders are
//! classes with method chaining, the serde types the classes of
//! [`Emitter::types`] and the conversions normalizer functions over the
//! native union of the types they accept. PHP has no generics: the type
//! parameters are erased and the element types are phpdoc.

use crate::codegen::lowered::*;
use crate::codegen::pass::dict_global;
use crate::codegen::pass::is_statement;
use crate::codegen::pass::normalizer;
use crate::codegen::pass::return_tail;
use crate::codegen::print;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write;

mod client;
mod types;

/// `Result::unwrap_err` of a call that throws its error.
const UNWRAP_ERR: &str = "/**
 * @template E of \\Throwable
 * @param class-string<E> $error
 * @return E
 */
function unwrap_err(callable $call, string $error): \\Throwable
{
    try {
        $call();
    } catch (\\Throwable $e) {
        if ($e instanceof $error) {
            return $e;
        }

        throw $e;
    }

    throw new \\RuntimeException('called `Result::unwrap_err()` on an `Ok` value');
}
";

/// Whether the test holds for all the values.
const EVERY: &str = "/**
 * @param array<mixed> $values
 * @param callable(mixed): bool $test
 */
function every(array $values, callable $test): bool
{
    foreach ($values as $value) {
        if (!$test($value)) {
            return false;
        }
    }

    return true;
}
";

/// The (key, value) entries of a caller's object or associative array.
const ENTRIES: &str = "/**
 * @param object|array<mixed> $value
 * @return array<array{string, mixed}>
 */
function entries(object|array $value): array
{
    $entries = [];

    foreach (is_object($value) ? get_object_vars($value) : $value as $k => $v) {
        $entries[] = [(string) $k, $v];
    }

    return $entries;
}
";

/// Configuration for the PHP emitter.
#[derive(Clone, Debug, Default)]
pub struct PhpConfig {
    /// The comment the file starts with (after `<?php`).
    pub header: String,
    /// The PHP namespace, e.g. `Agnesoft\\AgdbApi`.
    pub namespace: String,
    /// The `require_once` of the types file, relative to the emitted file.
    pub types_require: String,
}

/// An emitted PHP module.
#[derive(Debug)]
pub struct Php {
    pub code: String,
    /// What PHP represents differently from Rust.
    pub notes: Vec<String>,
    /// The expressions without a PHP form, `function: expression`, emitted
    /// as `unsupported()`.
    pub unsupported: Vec<String>,
}

/// The PHP emitter of a lowered module.
pub struct Emitter<'a> {
    m: &'a Module,
    config: &'a PhpConfig,
    out: String,
    this: &'static str,
    notes: Vec<String>,
    unsupported: Vec<String>,
    /// The function being emitted, for [`Php::unsupported`].
    current: String,
    /// The conversion targets with an `is_into_*` guard.
    guarded: BTreeSet<String>,
    /// The conversion targets with a `try_into_*` of a caller's value.
    checked: BTreeSet<String>,
    /// The generics of the current function and its class.
    generics: Vec<Generic>,
    /// The indent of the current statement, for the bodies of its closures.
    indent: usize,
    /// The traits are types bounding the generics, as in a
    /// [client](Emitter::client), not the callers' objects.
    pub(crate) bounded: bool,
    /// The helpers the code calls, such as [`UNWRAP_ERR`].
    helpers: BTreeSet<&'static str>,
    /// The types of the arms of the normalizers, by target.
    accepted: BTreeMap<String, Vec<Ty>>,
    /// The types another module declares, such as the types file.
    external: BTreeSet<String>,
    /// The normalizers whose accepted types are being expanded.
    expanding: RefCell<Vec<String>>,
    /// The lists a length test of the enclosing `if` proves non-empty.
    nonempty: Vec<String>,
    /// The next function has effects, `@phpstan-impure`: PHPStan does not
    /// remember its results.
    impure: bool,
}

impl<'a> Emitter<'a> {
    pub fn new(m: &'a Module, config: &'a PhpConfig) -> Self {
        let accepted = m
            .functions
            .iter()
            .filter_map(|f| {
                let arms = type_case(f)?;
                let to = f.name.trim_start_matches("into_").to_owned();
                Some((to, arms.iter().map(|(ty, _, _)| ty.clone()).collect()))
            })
            .collect();

        Self {
            m,
            config,
            out: String::new(),
            this: "$this",
            notes: Vec::new(),
            unsupported: Vec::new(),
            current: String::new(),
            guarded: BTreeSet::new(),
            checked: BTreeSet::new(),
            generics: Vec::new(),
            indent: 0,
            bounded: false,
            helpers: BTreeSet::new(),
            accepted,
            external: BTreeSet::new(),
            expanding: RefCell::new(Vec::new()),
            nonempty: Vec::new(),
            impure: false,
        }
    }

    /// The emitter referring to the types the `types` module declares.
    pub fn with_types(mut self, types: &Module) -> Self {
        self.external = types
            .classes
            .keys()
            .chain(types.enums.keys())
            .cloned()
            .collect();
        self
    }

    /// The query builder module: the interfaces of the traits, the records,
    /// the dictionaries, the normalizers, the methods of the data types and
    /// the builders.
    pub fn module(mut self) -> Php {
        let m = self.m;

        for name in m.traits.keys() {
            self.trait_interface(name);
        }

        for name in &m.records {
            self.record(&m.classes[name]);
        }

        self.dicts();

        for f in &m.functions {
            if let Some(arms) = type_case(f) {
                arms.iter()
                    .for_each(|(ty, _, _)| into_targets(ty, &mut self.guarded));
            }
        }

        let mut checked = BTreeSet::new();

        for f in m.funcs() {
            let mut body = f.body.clone();
            rewrite_body(&mut body, &mut |e| {
                if let (K::Fields(_), Ty::List(entry)) = (&e.k, &e.ty)
                    && let Ty::Tuple(kv) = entry.as_ref()
                {
                    kv.iter().for_each(|t| caller_targets(t, &mut checked));
                }
            });
        }

        checked.retain(|t| self.accepted.contains_key(t));
        self.guarded.extend(checked.iter().cloned());
        self.checked = checked;

        for f in &m.functions {
            self.normalizer(f);
        }

        self.data_methods();

        for b in &m.builders {
            self.class(&m.classes[b]);
        }

        let mut head = self.php_header();

        for h in &self.helpers {
            head.push_str(h);
            head.push('\n');
        }

        Php {
            code: head + &self.out,
            notes: self.notes,
            unsupported: self.unsupported,
        }
    }

    /// The tests as the PHPUnit test class `name`, requiring `module` and
    /// the PHP files of the glue modules (paths relative to the tests),
    /// after the dictionaries of the [test types](Module::test_types).
    pub fn tests(mut self, name: &str, module: &str, glue: &[(&str, &str)]) -> Php {
        let m = self.m;
        self.test_dicts();
        self.line(
            0,
            &format!("final class {name} extends \\PHPUnit\\Framework\\TestCase {{"),
        );

        for (i, f) in m.tests.iter().enumerate() {
            if i > 0 {
                self.line(0, "");
            }

            // WHY: PHPUnit has no nested suites, the suite is in the name.
            self.current = f.name.clone();
            let test = to_camel_case(&f.name);
            self.line(1, &format!("public function test{test}(): void {{"));

            match f.ignore.as_deref() {
                Some(reason) => {
                    let reason = if reason.is_empty() { "ignored" } else { reason };
                    self.line(
                        2,
                        &format!("$this->markTestSkipped('{}');", escape_php(reason)),
                    );
                }
                None => {
                    if !f.body.iter().any(|e| e.any(&asserts)) {
                        self.line(2, "$this->expectNotToPerformAssertions();");
                    }

                    self.block(&f.body, 2);
                }
            }

            self.line(1, "}");
        }

        self.line(0, "}");

        let mut head = self.php_header();
        let mut required: Vec<&str> = Vec::new();

        for path in std::iter::once(module).chain(glue.iter().map(|(_, p)| *p)) {
            if !path.is_empty() && !required.contains(&path) {
                required.push(path);
            }
        }

        for path in &required {
            let _ = writeln!(head, "require_once __DIR__ . '/{path}';");
        }

        if !required.is_empty() {
            head.push('\n');
        }

        for h in &self.helpers {
            head.push_str(h);
            head.push('\n');
        }

        Php {
            code: head + &self.out,
            notes: self.notes,
            unsupported: self.unsupported,
        }
    }

    // ── Types ────────────────────────────────────────────────────────────

    /// The native type: the element types of the arrays are erased.
    pub(crate) fn ty(&self, ty: &Ty) -> String {
        match ty {
            Ty::Unit => "null".into(),
            Ty::Bool => "bool".into(),
            Ty::Int(_) => "int".into(),
            Ty::Float => "float".into(),
            Ty::Str => "string".into(),
            Ty::List(_) | Ty::Tuple(_) => "array".into(),
            Ty::Option(inner) => union(vec![self.ty(inner), "null".into()], true),
            Ty::Named(name, _) => match self.alias(name) {
                Some(alias) => self.ty(&alias),
                None if self.is_declared(name) => name.clone(),
                None => "mixed".into(),
            },
            Ty::Param(p) if self.is_reflective(p) => "object|array".into(),
            Ty::Param(p) => self.bound(p).unwrap_or_else(|| "mixed".into()),
            Ty::Into(to) => self.expanded(to, true),
            Ty::Dict(tr, _) => tr.clone(),
            Ty::Ref(inner) => self.ty(inner),
            Ty::Fn => "callable".into(),
            Ty::SelfTy | Ty::Result(..) | Ty::Unknown => "mixed".into(),
        }
    }

    /// The phpdoc type, with the element types of the arrays.
    pub(crate) fn doc_ty(&self, ty: &Ty) -> String {
        match ty {
            Ty::List(inner) => format!("array<{}>", self.doc_ty(inner)),
            Ty::Tuple(items) => {
                let items: Vec<String> = items.iter().map(|t| self.doc_ty(t)).collect();
                format!("array{{{}}}", items.join(", "))
            }
            Ty::Option(inner) => union(vec![self.doc_ty(inner), "null".into()], false),
            Ty::Named(name, _) => match self.alias(name) {
                Some(alias) => self.doc_ty(&alias),
                None => self.ty(ty),
            },
            Ty::Param(p) if self.is_reflective(p) => "object|array<string, mixed>".into(),
            Ty::Into(to) => self.expanded(to, false),
            Ty::Ref(inner) => self.doc_ty(inner),
            _ => self.ty(ty),
        }
    }

    /// The type of a parameter or a property: PHP 8.1 has no `null` type.
    fn param_ty(&self, ty: &Ty) -> String {
        match self.ty(ty).as_str() {
            "null" => "mixed".into(),
            t => t.into(),
        }
    }

    fn ret_ty(&self, ty: &Ty) -> String {
        match ty {
            Ty::Unit => "void".into(),
            ty => self.param_ty(ty),
        }
    }

    fn accepted(&self, to: &str) -> &[Ty] {
        self.accepted.get(to).map_or(&[], Vec::as_slice)
    }

    /// The union of the types the normalizer accepts, `mixed` where the
    /// normalizers accept each other.
    fn expanded(&self, to: &str, native: bool) -> String {
        if self.expanding.borrow().iter().any(|t| t == to) {
            return "mixed".into();
        }

        self.expanding.borrow_mut().push(to.to_owned());
        let types: Vec<String> = self
            .accepted(to)
            .iter()
            .map(|t| if native { self.ty(t) } else { self.doc_ty(t) })
            .collect();
        self.expanding.borrow_mut().pop();
        union(types, native)
    }

    /// The type a newtype or a transparent struct stands for: its field,
    /// as serde serializes it.
    fn alias(&self, name: &str) -> Option<Ty> {
        if let Some(ty) = self.m.newtypes.get(name) {
            return Some(ty.clone());
        }

        let wire = self.m.wire.get(name)?;
        let c = self.m.classes.get(name)?;
        let fields: Vec<&Ty> = c
            .fields
            .iter()
            .filter(|(f, _)| wire.members.get(f).is_some_and(|m| !m.skip))
            .map(|(_, ty)| ty)
            .collect();

        match fields.as_slice() {
            [ty] if wire.transparent || (wire.shape == Shape::Tuple && c.fields.len() == 1) => {
                Some((*ty).clone())
            }
            _ => None,
        }
    }

    /// Whether PHP has the type: a class, an enum or an interface.
    fn is_declared(&self, name: &str) -> bool {
        self.m.classes.contains_key(name)
            || self.m.enums.contains_key(name)
            || self.m.opaque.contains_key(name)
            || self.m.traits.contains_key(name)
            || self.external.contains(name)
    }

    /// Whether the enum is a PHP backed enum: externally tagged unit
    /// variants are the strings of their names.
    pub(crate) fn is_backed(&self, en: &str) -> bool {
        self.m.enums.get(en).is_some_and(|e| {
            !e.variants.is_empty()
                && e.variants.iter().all(|v| matches!(v, Variant::Unit(_)))
                && self
                    .m
                    .wire
                    .get(en)
                    .is_none_or(|w| w.tagging == Tagging::External)
        })
    }

    /// Whether the values of the type are objects, compared by `==`.
    fn is_object(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Named(name, _) => match self.alias(name) {
                Some(alias) => self.is_object(&alias),
                None => !self.is_backed(name),
            },
            Ty::Option(inner) | Ty::Ref(inner) => self.is_object(inner),
            Ty::List(_) | Ty::Tuple(_) => true,
            _ => false,
        }
    }

    fn generic(&self, p: &str) -> Option<&Generic> {
        self.generics.iter().find(|g| g.name == p).or_else(|| {
            self.m
                .functions
                .iter()
                .flat_map(|f| &f.generics)
                .find(|g| g.name == p)
        })
    }

    /// Whether the generic is bounded by a reflective trait: its values are
    /// the objects or associative arrays of the caller.
    fn is_reflective(&self, p: &str) -> bool {
        !self.bounded
            && self
                .generic(p)
                .is_some_and(|g| g.bounds.iter().any(|(b, _)| self.m.is_reflective(b)))
    }

    /// The trait of the module bounding the generic.
    fn bound(&self, p: &str) -> Option<String> {
        self.generic(p)?
            .bounds
            .iter()
            .map(|(b, _)| b)
            .find_map(|b| self.emitted_trait(b))
    }

    /// The trait, or for a marker trait its supertrait, with a PHP type.
    fn emitted_trait(&self, name: &str) -> Option<String> {
        match self.m.traits.get(name) {
            Some(sigs) if !sigs.is_empty() => Some(name.to_owned()),
            Some(_) => self
                .m
                .supertraits
                .get(name)
                .and_then(|supers| supers.iter().find_map(|s| self.emitted_trait(s))),
            None => None,
        }
    }

    /// Whether the type is a builder or opaque class.
    fn is_class(&self, name: &str) -> bool {
        self.m.is_builder(name) || self.m.opaque.contains_key(name)
    }

    /// Whether the value is an object with the fields as properties.
    fn has_properties(&self, e: &Expr) -> bool {
        matches!(e.k, K::This)
            || e.ty.name().is_some_and(|n| {
                self.is_class(n) || (self.m.classes.contains_key(n) && self.alias(n).is_none())
            })
    }

    /// The signatures of the interface of a trait.
    fn interface_sigs(&self, name: &str) -> impl Iterator<Item = &'a Func> + use<'a> {
        let m = self.m;
        let reflective = m.is_reflective(name);
        m.traits[name]
            .iter()
            .filter(move |f| !reflective || f.recv.is_none())
    }

    fn self_ty(&self, class: &str) -> Ty {
        self.m
            .newtypes
            .get(class)
            .cloned()
            .unwrap_or_else(|| Ty::named(class))
    }

    // ── Literals ─────────────────────────────────────────────────────────

    fn lit(lit: &Lit) -> String {
        match lit {
            Lit::Bool(b) => b.to_string(),
            Lit::Int(i) => i.to_string(),
            Lit::Float(f) => format!("{f:?}"),
            Lit::Str(s) => php_string(s),
            Lit::Unit => "null".into(),
        }
    }

    fn list(&mut self, items: &[Expr]) -> String {
        items
            .iter()
            .map(|e| self.expr(e))
            .collect::<Vec<_>>()
            .join(", ")
    }

    // ── Expressions ──────────────────────────────────────────────────────

    pub(crate) fn expr(&mut self, e: &Expr) -> String {
        match &e.k {
            K::This => self.this.into(),
            K::Local(name) => format!("${name}"),
            K::Lit(lit) => Self::lit(lit),
            K::Array(items) | K::Tuple(items) => format!("[{}]", self.list(items)),
            K::Construct { class, fields } if self.is_class(class) => {
                let args: Vec<String> = self.m.classes[class]
                    .fields
                    .iter()
                    .map(|(name, _)| {
                        fields
                            .iter()
                            .find(|(f, _)| f == name)
                            .map_or("null".into(), |(_, value)| self.expr(value))
                    })
                    .collect();
                format!("new {class}({})", args.join(", "))
            }
            K::Construct { class, fields } if self.m.test_types.contains(class) => {
                let fields: Vec<String> = fields
                    .iter()
                    .map(|(name, value)| format!("'{}' => {}", escape_php(name), self.expr(value)))
                    .collect();
                format!("(object) [{}]", fields.join(", "))
            }
            K::Construct { class, fields } if self.alias(class).is_some() && fields.len() == 1 => {
                self.expr(&fields[0].1)
            }
            K::Construct { class, fields } => {
                let wire = self.m.wire.get(class);
                let fields: Vec<String> = fields
                    .iter()
                    .filter(|(name, _)| {
                        wire.and_then(|w| w.members.get(name))
                            .is_none_or(|m| !m.skip)
                    })
                    .map(|(name, value)| format!("{}: {}", php_member(name), self.expr(value)))
                    .collect();
                format!("new {class}({})", fields.join(", "))
            }
            K::Variant { en, payload, .. } if en == "Option" => match payload {
                Some(p) => self.expr(p),
                None => "null".into(),
            },
            K::Variant { en, var, payload } => self.variant(en, var, payload.as_deref()),
            K::Path(path) => path.join("::"),
            K::Field { base, name }
                if name.parse::<usize>().is_ok() && !self.has_properties(base) =>
            {
                format!("{}[{name}]", self.receiver(base))
            }
            K::Field { base, name } => format!("{}->{}", self.receiver(base), php_member(name)),
            K::Payload { base, en, var } => match self.m.variant(en, var) {
                Some(Variant::Struct(..)) => self.expr(base),
                _ => format!("{}->value", self.receiver(base)),
            },
            K::Unwrap(value) | K::Ref(value) | K::Deref(value) => self.expr(value),
            K::Index { base, index } => {
                format!("{}[{}]", self.receiver(base), self.expr(index))
            }
            K::Call {
                callee: Callee::Intrinsic(Intrinsic::UnwrapErr),
                recv,
                ..
            } => {
                self.helpers.insert(UNWRAP_ERR);
                let inner = recv
                    .as_deref()
                    .map(|r| match &r.k {
                        K::Await(value) => self.expr(value),
                        _ => self.expr(r),
                    })
                    .unwrap_or_default();
                let error = match &e.ty {
                    Ty::Named(name, _) => name.as_str(),
                    _ => "\\Throwable",
                };
                format!("unwrap_err(fn() => {inner}, {error}::class)")
            }
            K::Call {
                callee: callee @ Callee::Trait { trait_, name, .. },
                recv,
                args,
            } if self.decodes(trait_, name, &e.ty) => {
                let call = self.call(callee, recv.as_deref(), args);
                self.decode(&e.ty, &call)
            }
            K::Call { callee, recv, args } => self.call(callee, recv.as_deref(), args),
            K::Convert { value, to } => {
                format!("{}({})", normalizer(to), self.expr(value))
            }
            K::Fields(value) => self.fields(value, &e.ty),
            K::Binary { op, l, r } => {
                let objects = self.is_object(&l.ty) || self.is_object(&r.ty);
                let op = match *op {
                    "==" if !objects => "===",
                    "!=" if !objects => "!==",
                    "+" if l.ty == Ty::Str => ".",
                    op => op,
                };
                format!("{} {op} {}", self.operand(l), self.operand(r))
            }
            K::Not(value)
                if matches!(
                    value.k,
                    K::Binary { .. }
                        | K::Call {
                            callee: Callee::Intrinsic(Intrinsic::IsEmpty),
                            ..
                        }
                ) =>
            {
                format!("!({})", self.expr(value))
            }
            K::Not(value) => format!("!{}", self.expr(value)),
            K::If {
                cond,
                then,
                els: Some(els),
            } if then.len() == 1 && els.len() == 1 => format!(
                "({} ? {} : {})",
                self.expr(cond),
                self.expr(returned(&then[0])),
                self.expr(returned(&els[0]))
            ),
            K::Closure { params, body } => self.closure(params, body),
            K::Await(value) => self.expr(value),
            K::Format(pieces) => self.concat(pieces),
            K::Cast(value) => {
                let cast = match &e.ty {
                    Ty::Int(_) => "(int) ",
                    Ty::Float => "(float) ",
                    _ => "",
                };
                format!("{cast}{}", self.operand(value))
            }
            K::Panic(message) => {
                format!("throw new \\RuntimeException('{}')", escape_php(message))
            }
            _ => self.unsupported(&print::expr(e)),
        }
    }

    /// The expression as the receiver of a call or a property: `new`, a
    /// ternary or an operator in parentheses.
    fn receiver(&mut self, e: &Expr) -> String {
        let s = self.expr(e);

        match e.k {
            K::Construct { .. } | K::Binary { .. } | K::Closure { .. } | K::Cast(_) => {
                format!("({s})")
            }
            _ => s,
        }
    }

    /// The operand of an operator: a nested operator in parentheses.
    fn operand(&mut self, e: &Expr) -> String {
        let s = self.expr(e);

        match e.k {
            K::Binary { .. } => format!("({s})"),
            _ => s,
        }
    }

    /// A variant: the case of a backed enum or the factory of its class.
    fn variant(&mut self, en: &str, var: &str, payload: Option<&Expr>) -> String {
        if self.is_backed(en) {
            return format!("{en}::{var}");
        }

        match (self.m.variant(en, var), payload) {
            (
                Some(Variant::Struct(..)),
                Some(Expr {
                    k: K::Construct { fields, .. },
                    ..
                }),
            ) => {
                let fields: Vec<String> = fields
                    .iter()
                    .map(|(name, value)| format!("{}: {}", php_member(name), self.expr(value)))
                    .collect();
                format!("{en}::{var}({})", fields.join(", "))
            }
            (_, Some(p)) => format!("{en}::{var}({})", self.expr(p)),
            (_, None) => format!("{en}::{var}()"),
        }
    }

    fn closure(&mut self, params: &[String], body: &[Expr]) -> String {
        let declared: Vec<String> = params.iter().map(|p| format!("${p}")).collect();
        let declared = declared.join(", ");

        if let [one] = body
            && !is_block_statement(one)
            && !mutates(one)
        {
            return format!("fn({declared}) => {}", self.expr(returned(one)));
        }

        let captured = captures(params, body, self.this == "$self");
        let uses = if captured.is_empty() {
            String::new()
        } else {
            let captured: Vec<String> = captured.iter().map(|c| format!("&${c}")).collect();
            format!(" use ({})", captured.join(", "))
        };
        let saved = std::mem::take(&mut self.out);
        self.block(body, self.indent + 1);
        let body = std::mem::replace(&mut self.out, saved);
        format!(
            "function ({declared}){uses} {{\n{body}{}}}",
            "    ".repeat(self.indent)
        )
    }

    /// String concatenation of the `format!` pieces.
    fn concat(&mut self, pieces: &[Expr]) -> String {
        let mut parts = Vec::new();
        self.concat_pieces(pieces, &mut parts);

        if parts.is_empty() {
            return "''".into();
        }

        parts.join(" . ")
    }

    fn concat_pieces(&mut self, pieces: &[Expr], out: &mut Vec<String>) {
        for p in pieces {
            match &p.k {
                K::Lit(Lit::Str(s)) => {
                    if !s.is_empty() {
                        out.push(php_string(s));
                    }
                }
                K::Format(nested) => self.concat_pieces(nested, out),
                _ if matches!(p.ty, Ty::Bool) => {
                    let piece = self.expr(p);
                    out.push(format!("({piece} ? 'true' : 'false')"));
                }
                _ => {
                    let piece = self.operand(p);
                    out.push(piece);
                }
            }
        }
    }

    fn call(&mut self, callee: &Callee, recv: Option<&Expr>, args: &[Expr]) -> String {
        let a = if matches!(
            callee,
            Callee::Intrinsic(Intrinsic::AssertEq | Intrinsic::AssertNe)
        ) {
            String::new()
        } else {
            self.list(args)
        };

        if let (
            Callee::Member { name, .. } | Callee::Trait { name, .. },
            Some(Expr {
                k: K::Path(path), ..
            }),
        ) = (callee, recv)
            && let [dict] = path.as_slice()
        {
            return format!("{dict}::{name}({a})");
        }

        let unwraps = matches!(
            callee,
            Callee::Intrinsic(
                Intrinsic::Expect
                    | Intrinsic::Unwrap
                    | Intrinsic::UnwrapOrDefault
                    | Intrinsic::MapSome
            )
        );
        let bare = recv.filter(|_| unwraps).and_then(|r| self.bare(r));

        if let (Some((value, true)), Callee::Intrinsic(i)) = (&bare, callee) {
            return match i {
                Intrinsic::MapSome => format!("({a})({value})"),
                _ => value.clone(),
            };
        }

        let r = match &bare {
            Some((value, _)) => format!("({value} ?? null)"),
            None => recv.map(|r| self.receiver(r)).unwrap_or_default(),
        };

        match callee {
            Callee::Member { class, name, .. } if !self.is_class(class) => {
                let a = if a.is_empty() {
                    r.clone()
                } else {
                    format!("{r}, {a}")
                };
                format!("{class}_{name}({a})")
            }
            Callee::Member { name, .. } | Callee::Trait { name, .. } => {
                format!("{r}->{name}({a})")
            }
            Callee::Static { class, name } if !self.is_class(class) => {
                format!("{class}_{name}({a})")
            }
            Callee::Static { class, name } => format!("{class}::{name}({a})"),
            Callee::Extern(name) => format!("{name}({a})"),
            Callee::Intrinsic(i) => {
                let text = recv.is_some_and(|r| r.ty.strip_ref() == &Ty::Str);
                let value = bare.map_or_else(|| r.clone(), |(value, _)| value);
                self.intrinsic(i, &r, &value, &a, args, text)
            }
            Callee::Path(..) | Callee::Method(..) => self.unsupported(&format!("{callee:?}")),
        }
    }

    /// The element of an option of a list without its `?? null`, the
    /// unwrapping supplies the fallback, and whether it is certain: the
    /// pop of a list proven non-empty.
    fn bare(&mut self, e: &Expr) -> Option<(String, bool)> {
        let K::Call {
            callee: Callee::Intrinsic(i),
            recv: Some(list),
            args,
        } = &e.k
        else {
            return None;
        };

        match i {
            Intrinsic::Find => {
                let (r, a) = (self.receiver(list), self.list(args));
                Some((first_of(&r, &a), false))
            }
            Intrinsic::LastMut => Some((last_of(&self.receiver(list)), false)),
            Intrinsic::Pop => {
                let r = self.receiver(list);
                let at = self.nonempty.iter().position(|n| *n == r)?;
                // WHY: PHPStan forgets the length of a popped list.
                self.nonempty.remove(at);
                Some((format!("array_pop({r})"), true))
            }
            _ => None,
        }
    }

    /// The intrinsic of the receiver `r`, `value` the option an unwrapping
    /// replaces the `?? null` of.
    fn intrinsic(
        &mut self,
        i: &Intrinsic,
        r: &str,
        value: &str,
        a: &str,
        args: &[Expr],
        text: bool,
    ) -> String {
        match i {
            Intrinsic::Push => match r.strip_prefix('(').and_then(|s| s.rsplit_once(" ?? throw")) {
                Some((place, _)) => format!("{place}[] = {a}"),
                None => format!("{r}[] = {a}"),
            },
            Intrinsic::Pop => format!("array_pop({r})"),
            Intrinsic::LastMut => format!("({} ?? null)", last_of(r)),
            Intrinsic::Len if text => format!("strlen({r})"),
            Intrinsic::Len => format!("count({r})"),
            Intrinsic::IsEmpty if text => format!("{r} === ''"),
            Intrinsic::IsEmpty => format!("count({r}) === 0"),
            Intrinsic::Extend => format!("array_push({r}, ...{a})"),
            Intrinsic::Reserve => "null".into(),
            Intrinsic::UnwrapOrDefault => format!("({value} ?? {a})"),
            Intrinsic::Expect => format!("({value} ?? throw new \\RuntimeException({a}))"),
            Intrinsic::Unwrap => format!(
                "({value} ?? throw new \\RuntimeException('called `Option::unwrap()` on a `None` value'))"
            ),
            Intrinsic::IsSome => format!("({r} !== null)"),
            Intrinsic::IsNone => format!("({r} === null)"),
            Intrinsic::MapSome => {
                let o = fresh(args, "some");
                format!("(fn(${o}) => ${o} === null ? null : ({a})(${o}))({r})")
            }
            Intrinsic::Find => format!("({} ?? null)", first_of(r, a)),
            Intrinsic::Any => format!("count(array_filter({r}, {a})) > 0"),
            Intrinsic::All => format!("count(array_filter({r}, {a})) === count({r})"),
            Intrinsic::SortByKey => format!("usort({r}, fn($a, $b) => ({a})($a) <=> ({a})($b))"),
            Intrinsic::Remove => format!("array_splice({r}, {a}, 1)[0]"),
            Intrinsic::Repeat => format!("str_repeat({r}, {a})"),
            Intrinsic::PercentEncode => format!("rawurlencode({a})"),
            Intrinsic::Assert => format!("$this->assertTrue({a})"),
            Intrinsic::Map | Intrinsic::IterForEach => format!("array_map({a}, {r})"),
            Intrinsic::MapOk => format!("({a})({r})"),
            Intrinsic::StartsWith => format!("str_starts_with({r}, {a})"),
            Intrinsic::ToAsciiLowercase => format!("strtolower({r})"),
            Intrinsic::TrimEndMatches if args.first().and_then(Expr::single_char).is_some() => {
                format!("rtrim({r}, {a})")
            }
            Intrinsic::TrimEndMatches => self
                .unsupported("trim_end_matches of other than a printable ASCII character literal"),
            Intrinsic::AssertEq => self.assert_eq(args, "assertEquals"),
            Intrinsic::AssertNe => self.assert_eq(args, "assertNotEquals"),
            Intrinsic::MemTake | Intrinsic::MemSwap | Intrinsic::UnwrapErr => {
                self.unsupported(&format!("{i:?}"))
            }
        }
    }

    /// PHPUnit's `expected, actual` are Rust's `left, right` swapped.
    fn assert_eq(&mut self, args: &[Expr], assert: &str) -> String {
        let left = self.expr(&args[0]);
        let right = self.expr(&args[1]);
        format!("$this->{assert}({right}, {left})")
    }

    /// Whether the call of the trait method returns a value the client
    /// decodes: its type is a generic of the method.
    fn decodes(&self, trait_: &str, name: &str, ty: &Ty) -> bool {
        self.bounded
            && is_concrete(ty)
            && self.m.traits.get(trait_).is_some_and(|sigs| {
                sigs.iter()
                    .any(|f| f.name == name && f.generics.iter().any(|g| f.ret.mentions(&g.name)))
            })
    }

    pub(crate) fn unsupported(&mut self, what: &str) -> String {
        self.unsupported.push(format!("{}: `{what}`", self.current));
        "unsupported()".into()
    }

    fn test(&mut self, test: &Test) -> String {
        match test {
            Test::IsSome(base) => format!("{} !== null", self.expr(base)),
            Test::IsNone(base) => format!("{} === null", self.expr(base)),
            Test::IsVariant(base, en, var) if self.is_backed(en) => {
                format!("{} === {en}::{var}", self.expr(base))
            }
            Test::IsVariant(base, en, var) => {
                format!("{} instanceof {en}_{var}", self.expr(base))
            }
            Test::Eq(base, lit) => format!("{} === {}", self.expr(base), Self::lit(lit)),
        }
    }

    fn conditions(&mut self, tests: &[Test]) -> String {
        if tests.is_empty() {
            return "true".into();
        }

        tests
            .iter()
            .map(|t| self.test(t))
            .collect::<Vec<_>>()
            .join(" && ")
    }

    // ── Statements ───────────────────────────────────────────────────────

    /// `<?php`, the header comment, the namespace and the types.
    pub(crate) fn php_header(&self) -> String {
        let mut head = format!("<?php\n{}\n", self.config.header);

        if !self.config.namespace.is_empty() {
            let _ = write!(head, "\nnamespace {};\n", self.config.namespace);
        }

        if !self.config.types_require.is_empty() {
            let _ = write!(
                head,
                "\nrequire_once __DIR__ . '/{}.php';\n",
                self.config.types_require
            );
        }

        head.push('\n');
        head
    }

    pub(crate) fn line(&mut self, indent: usize, line: &str) {
        let _ = writeln!(self.out, "{}{line}", "    ".repeat(indent));
    }

    pub(crate) fn block(&mut self, body: &[Expr], indent: usize) {
        for s in body {
            self.stmt(s, indent);
        }
    }

    fn stmt(&mut self, s: &Expr, indent: usize) {
        let outer = std::mem::replace(&mut self.indent, indent);
        self.statement(s, indent);
        self.indent = outer;
    }

    fn statement(&mut self, s: &Expr, indent: usize) {
        match &s.k {
            K::Let { name, value } => {
                let value = value.as_deref().map_or("null".into(), |v| self.expr(v));
                self.line(indent, &format!("${name} = {value};"));
            }
            K::Assign { place, value } => {
                let (place, value) = (self.expr(place), self.expr(value));
                self.line(indent, &format!("{place} = {value};"));
            }
            K::Return(value) => {
                let value = value
                    .as_ref()
                    .map(|v| format!(" {}", self.expr(v)))
                    .unwrap_or_default();
                self.line(indent, &format!("return{value};"));
            }
            K::If { cond, then, els } => {
                let cond_expr = cond;
                let cond = self.expr(cond);

                if cond == "true" && els.is_none() {
                    return self.block(then, indent);
                }

                self.line(indent, &format!("if ({cond}) {{"));
                let proven = self.nonempty.len();

                if let Some(list) = nonempty(cond_expr) {
                    let list = self.receiver(list);
                    self.nonempty.push(list);
                }

                self.block(then, indent + 1);
                self.nonempty.truncate(proven);
                self.els(els.as_deref(), indent);
            }
            K::IfLet {
                pat,
                value,
                then,
                els,
            } => {
                let (tests, binds) = pat.projections(value);
                let cond = self.conditions(&tests);
                self.line(indent, &format!("if ({cond}) {{"));
                self.arm(&binds, then, indent + 1);
                self.els(els.as_deref(), indent);
            }
            K::Match { value, arms } => self.arms(value, arms, indent),
            K::Throw(value) => {
                let value = self.expr(value);
                self.line(indent, &format!("throw {value};"));
            }
            K::While { cond, body } => {
                let cond = self.expr(cond);
                self.line(indent, &format!("while ({cond}) {{"));
                self.block(body, indent + 1);
                self.line(indent, "}");
            }
            K::Call {
                callee: Callee::Intrinsic(Intrinsic::IterForEach),
                recv: Some(values),
                args,
            } if let [
                Expr {
                    k: K::Closure { params, body },
                    ..
                },
            ] = args.as_slice()
                && let [param] = params.as_slice() =>
            {
                let values = self.expr(values);
                self.line(indent, &format!("foreach ({values} as ${param}) {{"));
                self.block(body, indent + 1);
                self.line(indent, "}");
            }
            _ => {
                let e = self.expr(s);

                if e != "null" {
                    self.line(indent, &format!("{e};"));
                }
            }
        }
    }

    fn arm(&mut self, binds: &[(String, Expr)], body: &[Expr], indent: usize) {
        for (name, place) in binds {
            if body
                .iter()
                .any(|s| s.any(&|e| matches!(&e.k, K::Local(x) if x == name)))
            {
                let place = self.expr(place);
                self.line(indent, &format!("${name} = {place};"));
            }
        }

        self.block(body, indent);
    }

    fn arms(&mut self, value: &Expr, arms: &[(Pat, Vec<Expr>)], indent: usize) {
        let mut open = false;

        for (i, (pat, body)) in arms.iter().enumerate() {
            let (tests, binds) = pat.projections(value);

            if tests.is_empty() || i + 1 == arms.len() {
                if open {
                    self.line(indent, "} else {");
                    self.arm(&binds, body, indent + 1);
                    self.line(indent, "}");
                } else {
                    self.arm(&binds, body, indent);
                }

                return;
            }

            let cond = self.conditions(&tests);
            let keyword = if open { "} elseif" } else { "if" };
            self.line(indent, &format!("{keyword} ({cond}) {{"));
            self.arm(&binds, body, indent + 1);
            open = true;
        }
    }

    fn els(&mut self, els: Option<&[Expr]>, indent: usize) {
        match els {
            Some(
                els @ [
                    Expr {
                        k: K::If { .. } | K::IfLet { .. },
                        ..
                    },
                ],
            ) => {
                let saved = std::mem::take(&mut self.out);
                self.block(els, indent);
                let nested = std::mem::replace(&mut self.out, saved);
                let _ = write!(
                    self.out,
                    "{}}} else{}",
                    "    ".repeat(indent),
                    nested.trim_start()
                );
            }
            Some(els) if !els.is_empty() => {
                self.line(indent, "} else {");
                self.block(els, indent + 1);
                self.line(indent, "}");
            }
            _ => self.line(indent, "}"),
        }
    }

    // ── Normalizers ──────────────────────────────────────────────────────

    /// The test that a value is of the runtime representation of `ty`.
    fn guard(&mut self, ty: &Ty, v: &str) -> String {
        match ty {
            Ty::Bool => format!("is_bool({v})"),
            Ty::Int(_) => format!("is_int({v})"),
            Ty::Float => format!("is_float({v})"),
            Ty::Str => format!("is_string({v})"),
            Ty::Unit => format!("{v} === null"),
            Ty::List(inner) => {
                self.helpers.insert(EVERY);
                let inner = self.guard(inner, "$x");
                format!(
                    "is_array({v}) && array_is_list({v}) && every({v}, fn(mixed $x): bool => {inner})"
                )
            }
            Ty::Tuple(items) => {
                let mut guards = vec![
                    format!("is_array({v})"),
                    format!("array_is_list({v})"),
                    format!("count({v}) === {}", items.len()),
                ];

                for (i, t) in items.iter().enumerate() {
                    guards.push(self.guard(t, &format!("{v}[{i}]")));
                }

                guards.join(" && ")
            }
            Ty::Option(inner) => format!("({v} === null || {})", self.guard(inner, v)),
            Ty::Into(to) => format!("is_{}({v})", normalizer(to)),
            Ty::Param(_) => format!("(is_object({v}) || (is_array({v}) && !array_is_list({v})))"),
            Ty::Named(name, _) => match self.alias(name) {
                Some(alias) => self.guard(&alias, v),
                None => format!("{v} instanceof {name}"),
            },
            _ => "true".into(),
        }
    }

    /// The guard of the tuple arm without the tests of its elements the
    /// arrays of the `accepted` phpdoc type imply.
    fn tuple_guard(&mut self, items: &[Ty], accepted: &str) -> String {
        let mut guards = vec![
            "is_array($v)".to_owned(),
            "array_is_list($v)".to_owned(),
            format!("count($v) === {}", items.len()),
        ];

        for (i, t) in items.iter().enumerate() {
            let doc = self.doc_ty(t);
            let covers = alternatives(&doc);
            let implied = elements(accepted, items.len(), i).is_some_and(|tys| {
                tys.iter()
                    .all(|ty| alternatives(ty).iter().all(|a| covers.contains(a)))
            });

            if !implied {
                guards.push(self.guard(t, &format!("$v[{i}]")));
            }
        }

        guards.join(" && ")
    }

    fn normalizer(&mut self, f: &Func) {
        self.current = f.name.clone();
        self.generics = f.generics.clone();
        let Some(arms) = type_case(f) else {
            self.unsupported("a function other than a conversion");
            return;
        };
        let to = f.name.trim_start_matches("into_").to_owned();
        let v = Expr::local("v", Ty::Unknown);
        let mut arms = arms.to_vec();
        arms.sort_by_key(|(ty, _, _)| (shape_rank(ty), literal_rank(ty)));
        let mut guards: Vec<String> = Vec::new();
        let mut kept = Vec::new();

        for (ty, pat, body) in arms {
            let (tests, binds) = pat.projections(&v);
            let variant = matches!(pat, Pat::Variant { .. });
            let guard = if variant {
                self.conditions(&tests)
            } else {
                self.guard(&ty, "$v")
            };

            if guards.contains(&guard) {
                self.notes.push(format!(
                    "{to}: `{}` has the PHP representation of an earlier arm, dropped",
                    print::ty(&ty)
                ));
                continue;
            }

            guards.push(guard.clone());
            kept.push((ty, variant, binds, guard, body));
        }

        let into = Ty::Into(to.clone());

        if self.guarded.contains(&to) {
            let asserted = self.doc_ty(&into);

            if asserted != "mixed" {
                self.tags(0, &[format!("@phpstan-assert-if-true {asserted} $v")]);
            }

            self.line(0, &format!("function is_{}(mixed $v): bool {{", f.name));
            let all: Vec<String> = guards.iter().map(|g| format!("({g})")).collect();
            self.line(1, &format!("return {};", all.join(" || ")));
            self.line(0, "}\n");
        }

        self.docblock(0, &[("v".into(), into.clone())], Some(&f.ret));
        let (param, ret) = (self.param_ty(&into), self.ret_ty(&f.ret));
        self.line(0, &format!("function {}({param} $v): {ret} {{", f.name));
        let last = kept.len().saturating_sub(1);
        let accepted = self.doc_ty(&into);
        let mut natives: Vec<String> = alternatives(&param).into_iter().map(Into::into).collect();

        for (i, (ty, variant, binds, guard, mut body)) in kept.into_iter().enumerate() {
            // WHY: PHPStan reports the tests the accepted types imply.
            let guard = match &ty {
                Ty::Tuple(items) if !variant => self.tuple_guard(items, &accepted),
                _ => guard,
            };
            let guard = match guard.strip_prefix("is_array($v) && ") {
                Some(rest) if natives == ["array"] => rest.to_owned(),
                _ => guard,
            };

            if let Some(native) = native_of(&guard) {
                natives.retain(|n| n != native);
            }

            body.rewrite(&mut |e| {
                if let K::Local(n) = &e.k
                    && let Some((_, place)) = binds.iter().find(|(b, _)| b == n)
                    && !matches!(&place.k, K::Local(x) if x == n)
                {
                    *e = place.clone();
                }
            });
            // WHY: the tail arm and the guards PHPStan does not narrow by
            // (the lists, tuples and objects) cast as TS does.
            let tail = i == last;
            let narrowed = variant
                || matches!(
                    ty,
                    Ty::Bool | Ty::Int(_) | Ty::Float | Ty::Str | Ty::Named(..)
                );
            let indent = if tail { 1 } else { 2 };

            if !tail {
                self.line(1, &format!("if ({guard}) {{"));
            }

            if tail || !narrowed {
                let value = fresh(std::slice::from_ref(&body), "value");
                body.rewrite(&mut |e| {
                    if matches!(&e.k, K::Local(n) if n == "v") {
                        e.k = K::Local(value.clone());
                    }
                });
                self.line(
                    indent,
                    &format!("/** @var {} ${value} */", self.doc_ty(&ty)),
                );
                self.line(indent, &format!("${value} = $v;"));
            }

            if is_statement(&body) {
                let mut block = vec![body];
                return_tail(&mut block);
                self.block(&block, indent);
            } else {
                let body = self.expr(&body);
                self.line(indent, &format!("return {body};"));
            }

            if !tail {
                self.line(1, "}");
            }
        }

        self.line(0, "}\n");

        if self.checked.contains(&to) {
            self.line(0, &format!("function try_{}(mixed $v): {ret} {{", f.name));
            self.line(1, &format!("if (is_{}($v)) {{", f.name));
            self.line(2, &format!("return {}($v);", f.name));
            self.line(1, "}\n");
            self.line(
                1,
                &format!(
                    "throw new \\InvalidArgumentException('no {to} of ' . get_debug_type($v));"
                ),
            );
            self.line(0, "}\n");
        }
    }

    // ── Class / function emission ────────────────────────────────────────

    /// The phpdoc of the parameters and the return type PHP does not type.
    fn docblock(&mut self, indent: usize, params: &[(String, Ty)], ret: Option<&Ty>) {
        let mut tags = Vec::new();
        let impure = std::mem::take(&mut self.impure);

        for (n, t) in params {
            let doc = self.doc_ty(t);

            if doc != self.param_ty(t) {
                tags.push(format!("@param {doc} ${n}"));
            }
        }

        if let Some(ret) = ret.filter(|r| **r != Ty::Unit) {
            let doc = self.doc_ty(ret);

            if doc != self.ret_ty(ret) {
                tags.push(format!("@return {doc}"));
            }
        }

        if impure {
            tags.push("@phpstan-impure".into());
        }

        self.tags(indent, &tags);
    }

    pub(crate) fn tags(&mut self, indent: usize, tags: &[String]) {
        if tags.is_empty() {
            return;
        }

        self.line(indent, "/**");

        for tag in tags {
            self.line(indent, &format!(" * {tag}"));
        }

        self.line(indent, " */");
    }

    fn func(&mut self, f: &Func, indent: usize, prefix: &str) {
        self.current = f.name.clone();
        self.generics = f.generics.clone();
        self.docblock(indent, &f.params, Some(&f.ret));
        let signature = self.signature(f, prefix);
        self.line(indent, &format!("{signature} {{"));
        self.block(&f.body, indent + 1);
        self.line(indent, "}");
    }

    fn signature(&self, f: &Func, prefix: &str) -> String {
        let params: Vec<String> = f
            .params
            .iter()
            .map(|(n, t)| format!("{} ${n}", self.param_ty(t)))
            .collect();
        format!(
            "{prefix}function {}({}): {}",
            f.name,
            params.join(", "),
            self.ret_ty(&f.ret)
        )
    }

    fn trait_interface(&mut self, name: &str) {
        self.line(0, &format!("interface {name} {{"));

        for f in self.interface_sigs(name) {
            self.current = f.name.clone();
            self.generics = f.generics.clone();
            self.docblock(1, &f.params, Some(&f.ret));
            let signature = self.signature(f, "public ");
            self.line(1, &format!("{signature};"));
        }

        self.line(0, "}\n");
    }

    /// The promoted constructor of the fields.
    fn constructor(&mut self, fields: &[(String, Ty)], body: &str) {
        let fields: Vec<(String, Ty)> = fields
            .iter()
            .map(|(n, t)| (php_member(n), t.clone()))
            .collect();
        self.docblock(1, &fields, None);
        let params: Vec<String> = fields
            .iter()
            .map(|(n, t)| format!("public {} ${n}", self.param_ty(t)))
            .collect();
        self.line(
            1,
            &format!(
                "public function __construct({}) {{{body}}}",
                params.join(", ")
            ),
        );
    }

    fn record(&mut self, c: &Class) {
        self.current = c.name.clone();
        self.generics = c.generics.clone();
        self.line(0, &format!("class {} {{", c.name));
        self.constructor(&c.fields, "");
        self.line(0, "}\n");
    }

    /// The dictionaries of the trait implementations of the types other than
    /// the [test types](Module::test_types), classes of static methods.
    fn dicts(&mut self) {
        let m = self.m;

        for (tr, of) in m.dicts.iter().filter(|(_, of)| !m.test_types.contains(of)) {
            let Some(impls) = m.classes.get(of).and_then(|c| c.trait_impls.get(tr)) else {
                continue;
            };
            self.line(0, &format!("final class {} {{", dict_global(of, tr)));
            self.this = "$self";

            for (i, f) in impls.iter().enumerate() {
                let mut f = f.clone();

                if f.recv.is_some() {
                    f.params.insert(0, ("self".into(), self.self_ty(of)));
                }

                if i > 0 {
                    self.line(0, "");
                }

                self.func(&f, 1, "public static ");
            }

            self.this = "$this";
            self.line(0, "}\n");
        }
    }

    /// The dictionaries of the trait implementations of the
    /// [test types](Module::test_types): constants of an instance of a class
    /// implementing the trait's interface.
    fn test_dicts(&mut self) {
        let m = self.m;

        for (tr, of, impls) in m.test_dicts() {
            let name = dict_global(of, tr);
            self.line(0, &format!("final class _{name} implements {tr} {{"));

            for (i, f) in impls.iter().enumerate() {
                if i > 0 {
                    self.line(0, "");
                }

                if f.recv.is_some() {
                    self.current = name.clone();
                    self.unsupported(&format!("the method `{}` with a receiver", f.name));
                }

                let mut f = f.clone();
                // A direct Some return can use a narrower type than the interface.
                if let (Ty::Option(inner), [value]) = (&f.ret, f.body.as_slice())
                    && matches!(&returned(value).k, K::Variant { en, var, .. } if en == "Option" && var == "Some")
                    && **inner != Ty::Unit
                {
                    f.ret = (**inner).clone();
                }

                self.func(&f, 1, "public ");
            }

            self.line(0, "}\n");
            self.line(0, &format!("const {name} = new _{name}();\n"));
        }
    }

    fn data_methods(&mut self) {
        let m = self.m;
        let methods = m.enums.iter().map(|(n, e)| (n, &e.methods)).chain(
            m.classes
                .iter()
                .filter(|(n, _)| !m.is_builder(n))
                .map(|(n, c)| (n, &c.methods)),
        );

        for (name, methods) in methods {
            for f in methods {
                let mut f = f.clone();

                if f.recv.is_some() {
                    f.params.insert(0, ("self".into(), self.self_ty(name)));
                }

                f.name = format!("{name}_{}", f.name);
                self.this = "$self";
                self.func(&f, 0, "");
                self.this = "$this";
                self.out.push('\n');
            }
        }
    }

    pub(crate) fn class(&mut self, c: &Class) {
        let is_error = c.name.ends_with("Error");
        let extends = if is_error { " extends \\Exception" } else { "" };
        self.current = c.name.clone();
        self.generics = c.generics.clone();
        self.line(0, &format!("class {}{extends} {{", c.name));

        if !c.fields.is_empty() {
            let body = if is_error {
                " parent::__construct($this->to_string()); "
            } else {
                ""
            };
            self.constructor(&c.fields, body);
            self.line(0, "");
        }

        for f in &c.methods {
            let mut f = f.clone();
            f.generics.splice(0..0, c.generics.iter().cloned());
            let prefix = if f.recv.is_some() {
                "public "
            } else {
                "public static "
            };
            self.impure = self.bounded
                && f.recv.is_some()
                && f.body.iter().any(|s| {
                    s.any(&|e| {
                        matches!(
                            &e.k,
                            K::Call {
                                callee: Callee::Trait { .. },
                                ..
                            }
                        )
                    })
                });
            self.func(&f, 1, prefix);
            self.out.push('\n');
        }

        self.out.truncate(self.out.trim_end().len());
        self.out.push('\n');
        self.line(0, "}\n");
    }

    /// The entries of the caller's object `value` as the (key, value) list
    /// `ty`, converted by the normalizers.
    fn fields(&mut self, value: &Expr, ty: &Ty) -> String {
        let Ty::List(entry) = ty else {
            return self.unsupported(&print::ty(ty));
        };
        let Ty::Tuple(kv) = entry.as_ref() else {
            return self.unsupported(&print::ty(ty));
        };
        let [k, v] = kv.as_slice() else {
            return self.unsupported(&print::ty(ty));
        };
        self.helpers.insert(ENTRIES);
        let object = self.expr(value);
        format!(
            "array_map(fn($e) => [{}, {}], entries({object}))",
            self.caller_value(k, "$e[0]"),
            self.caller_value(v, "$e[1]")
        )
    }

    /// The value `v` of a caller's object as `ty`: converted by its
    /// normalizer, null as `None`.
    fn caller_value(&self, ty: &Ty, v: &str) -> String {
        match ty {
            Ty::Option(inner) => format!("{v} === null ? null : {}", self.caller_value(inner, v)),
            Ty::Named(n, _) if self.accepted.contains_key(n) => {
                format!("try_{}({v})", normalizer(n))
            }
            _ => v.into(),
        }
    }
}

// ── Free helpers ─────────────────────────────────────────────────────────

/// The normalizer targets of the caller values of the type.
fn caller_targets(ty: &Ty, out: &mut BTreeSet<String>) {
    match ty {
        Ty::Option(inner) => caller_targets(inner, out),
        Ty::Named(name, _) => {
            out.insert(name.clone());
        }
        _ => {}
    }
}

/// Whether the expression is an assertion of a test.
fn asserts(e: &Expr) -> bool {
    matches!(
        e.k,
        K::Call {
            callee: Callee::Intrinsic(
                Intrinsic::Assert | Intrinsic::AssertEq | Intrinsic::AssertNe
            ),
            ..
        }
    )
}

/// Whether the type has no generics or unknowns.
fn is_concrete(ty: &Ty) -> bool {
    match ty {
        Ty::Param(_) | Ty::Unknown | Ty::SelfTy => false,
        Ty::List(inner) | Ty::Option(inner) | Ty::Ref(inner) => is_concrete(inner),
        Ty::Tuple(items) | Ty::Named(_, items) => items.iter().all(is_concrete),
        _ => true,
    }
}

/// The union of the types, `mixed` when one is; natively without the
/// classes an `object` covers.
fn union(types: Vec<String>, native: bool) -> String {
    let mut atoms: Vec<&str> = Vec::new();

    for t in &types {
        for a in alternatives(t) {
            if !atoms.contains(&a) {
                atoms.push(a);
            }
        }
    }

    if atoms.is_empty() || atoms.contains(&"mixed") {
        return "mixed".into();
    }

    if native && atoms.contains(&"object") {
        atoms.retain(|a| !a.starts_with(char::is_uppercase));
    }

    atoms.join("|")
}

/// The alternatives of a union type.
fn alternatives(ty: &str) -> Vec<&str> {
    split_top(ty, '|')
}

/// The parts of the phpdoc type separated by `sep` outside its brackets.
fn split_top(ty: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut start = 0;

    for (i, c) in ty.char_indices() {
        match c {
            '<' | '{' => depth += 1,
            '>' | '}' => depth -= 1,
            c if c == sep && depth == 0 => {
                out.push(ty[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }

    out.push(ty[start..].trim());
    out
}

/// The types of the `i`th element of the arrays of `n` elements among the
/// alternatives of the phpdoc type, `None` without such arrays.
fn elements(ty: &str, n: usize, i: usize) -> Option<Vec<&str>> {
    let mut out = Vec::new();

    for a in alternatives(ty) {
        if let Some(items) = a.strip_prefix("array{").and_then(|a| a.strip_suffix('}')) {
            let items = split_top(items, ',');

            if items.len() == n {
                out.push(items[i]);
            }
        } else if let Some(inner) = a.strip_prefix("array<").and_then(|a| a.strip_suffix('>')) {
            out.push(inner);
        }
    }

    (!out.is_empty()).then_some(out)
}

/// The type the guard tests for exactly, `int` of `is_int($v)`.
fn native_of(guard: &str) -> Option<&str> {
    guard.strip_prefix("is_")?.strip_suffix("($v)")
}

/// The first element the filter `a` keeps of the list `r`.
fn first_of(r: &str, a: &str) -> String {
    format!("array_values(array_filter({r}, {a}))[0]")
}

/// The last element of the list `r`.
fn last_of(r: &str) -> String {
    format!("{r}[count({r}) - 1]")
}

/// The list the condition `len() > n` proves non-empty.
fn nonempty(cond: &Expr) -> Option<&Expr> {
    let K::Binary { op: ">", l, r } = &cond.k else {
        return None;
    };

    match (&l.k, &r.k) {
        (
            K::Call {
                callee: Callee::Intrinsic(Intrinsic::Len),
                recv: Some(list),
                ..
            },
            K::Lit(Lit::Int(_)),
        ) => Some(list),
        _ => None,
    }
}

fn php_member(name: &str) -> String {
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{name}")
    } else {
        name.to_owned()
    }
}

/// The value of a `return` or the expression.
fn returned(e: &Expr) -> &Expr {
    match &e.k {
        K::Return(Some(value)) => value,
        _ => e,
    }
}

/// The arms of a conversion function, `return typecase v {..}`.
fn type_case(f: &Func) -> Option<&[(Ty, Pat, Expr)]> {
    let [
        Expr {
            k: K::Return(Some(value)),
            ..
        },
    ] = f.body.as_slice()
    else {
        return None;
    };
    let K::TypeCase { arms, .. } = &value.k else {
        return None;
    };
    Some(arms)
}

fn into_targets(ty: &Ty, out: &mut BTreeSet<String>) {
    match ty {
        Ty::Into(to) => {
            out.insert(to.clone());
        }
        Ty::List(inner) | Ty::Option(inner) => into_targets(inner, out),
        Ty::Tuple(items) => items.iter().for_each(|t| into_targets(t, out)),
        _ => {}
    }
}

/// The order of the arms of a normalizer: the types of the Rust literals
/// without a suffix (`i32`, `f64`) first, the way they select the `From`
/// impl in Rust.
fn literal_rank(ty: &Ty) -> usize {
    match ty {
        Ty::Int("i64") => 1,
        Ty::Int("i32") => 0,
        Ty::Int(_) => 2,
        Ty::List(inner) => literal_rank(inner),
        _ => 0,
    }
}

/// The order of the arms by how specific their guards are.
fn shape_rank(ty: &Ty) -> usize {
    match ty {
        Ty::Bool | Ty::Int(_) => 0,
        Ty::Float | Ty::Str => 1,
        Ty::List(_) | Ty::Tuple(_) => 2,
        Ty::Named(..) => 3,
        Ty::Into(_) => 4,
        _ => 5,
    }
}

/// A local named `name` or with a number the body does not use.
fn fresh(body: &[Expr], name: &str) -> String {
    let used = |n: &str| {
        body.iter()
            .any(|s| s.any(&|e| matches!(&e.k, K::Local(x) if x == n)))
    };
    let mut out = name.to_owned();
    let mut i = 0;

    while used(&out) {
        out = format!("{name}{i}");
        i += 1;
    }

    out
}

/// Whether the expression writes a place: a closure of it captures by
/// reference.
fn mutates(e: &Expr) -> bool {
    e.any(&|e| {
        matches!(
            e.k,
            K::Assign { .. }
                | K::Call {
                    callee: Callee::Intrinsic(
                        Intrinsic::Push
                            | Intrinsic::Pop
                            | Intrinsic::Extend
                            | Intrinsic::Remove
                            | Intrinsic::SortByKey
                            | Intrinsic::IterForEach
                    ),
                    ..
                }
        )
    })
}

/// The locals of the enclosing function a closure body uses.
fn captures(params: &[String], body: &[Expr], this: bool) -> Vec<String> {
    let mut used = BTreeSet::new();
    let mut bound: BTreeSet<String> = params.iter().cloned().collect();
    let mut body = body.to_vec();
    rewrite_body(&mut body, &mut |e| match &e.k {
        K::Local(n) => {
            used.insert(n.clone());
        }
        K::This if this => {
            used.insert("self".to_owned());
        }
        K::Let { name, .. } => {
            bound.insert(name.clone());
        }
        K::Closure { params, .. } => bound.extend(params.iter().cloned()),
        K::IfLet { pat, .. } => pat_binds(pat, &mut bound),
        K::Match { arms, .. } => arms.iter().for_each(|(p, _)| pat_binds(p, &mut bound)),
        _ => {}
    });
    used.difference(&bound).cloned().collect()
}

fn pat_binds(pat: &Pat, out: &mut BTreeSet<String>) {
    match pat {
        Pat::Bind(name) => {
            out.insert(name.clone());
        }
        Pat::Variant { inner, .. } => inner.iter().for_each(|p| pat_binds(p, out)),
        Pat::Struct { fields, .. } => fields.iter().for_each(|(_, p)| pat_binds(p, out)),
        Pat::Wild | Pat::Lit(_) => {}
    }
}

/// Escape a string for PHP single-quoted strings.
fn escape_php(s: &str) -> String {
    let mut out = String::new();

    for c in s.chars() {
        match c {
            '\'' => out += "\\'",
            '\\' => out += "\\\\",
            c => out.push(c),
        }
    }

    out
}

/// The string literal: double quoted with escapes when it has control characters.
fn php_string(s: &str) -> String {
    if !s.chars().any(char::is_control) {
        return format!("'{}'", escape_php(s));
    }

    let mut out = String::from("\"");

    for c in s.chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            '$' => out += "\\$",
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            c if c.is_control() => out += &format!("\\u{{{:x}}}", u32::from(c)),
            c => out.push(c),
        }
    }

    out + "\""
}

/// Whether the statement has no expression form.
fn is_block_statement(e: &Expr) -> bool {
    match &e.k {
        K::Let { .. } | K::Assign { .. } | K::IfLet { .. } | K::Match { .. } | K::While { .. } => {
            true
        }
        K::If { then, els, .. } => then.len() != 1 || els.as_ref().is_none_or(|e| e.len() != 1),
        _ => false,
    }
}

/// The PHPUnit method name of a test: `suite::a_b` is `SuiteAB`.
fn to_camel_case(s: &str) -> String {
    s.split(['_', ':'])
        .filter_map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().to_string() + chars.as_str())
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::pass::*;
    use crate::codegen::test_utilities::SUITE;
    use crate::codegen::test_utilities::conversion;
    use crate::codegen::test_utilities::lower;
    use crate::codegen::test_utilities::suite;
    use crate::codegen::test_utilities::tested;
    use crate::codegen::ts::AcceptElementSources;
    use crate::codegen::ts::EraseCasts;
    use crate::codegen::ts::EraseTraits;
    use crate::codegen::ts::OmitSkippedDefaults;
    use crate::codegen::ts::RemoveDeadHelpers;
    use crate::codegen::ts::RenameShadowed;
    use crate::codegen::ts::UnescapeIdentifiers;
    use std::collections::BTreeMap;

    fn config() -> PhpConfig {
        PhpConfig {
            header: "// header".into(),
            namespace: "Test".into(),
            types_require: "".into(),
        }
    }

    fn emitted(source: &str, traits: &[&str], data: &[&str]) -> Php {
        let (mut m, errors) = lower(source, traits, data);
        assert_eq!(errors, Vec::<String>::new());
        passes(&mut m);
        Emitter::new(&m, &config()).module()
    }

    fn emitted_tests(source: &str, tests: &str, data: &[&str]) -> Php {
        let (mut m, errors) = tested(source, &[], tests, data);
        assert_eq!(errors, Vec::<String>::new());
        passes(&mut m);
        Emitter::new(&m, &config()).tests("Suite", "", &[])
    }

    fn passes(m: &mut Module) {
        let errors = Passes::new()
            .with(Resolve)
            .with(Prune)
            .with(ExplicitReturns)
            .with(Inline)
            .with(AcceptElementSources)
            .with(LowerConversions)
            .with(TraitDicts)
            .with(EraseOwnership)
            .with(InferEmptyLists)
            .with(TagResults)
            .with(EraseTraits)
            .with(EraseCasts)
            .with(EraseNewtypes)
            .with(UnescapeIdentifiers)
            .with(OmitSkippedDefaults)
            .with(RemoveDeadHelpers)
            .run(m, &mut |_, _| {});
        assert_eq!(
            errors.iter().map(ToString::to_string).collect::<Vec<_>>(),
            Vec::<String>::new()
        );
    }

    /// The passes of the route tests: those of the builder, [`ThrowErrors`]
    /// and [`RenameShadowed`].
    fn route_passes(m: &mut Module) {
        Passes::new()
            .with(Resolve)
            .with(Prune)
            .with(ExplicitReturns)
            .with(Inline)
            .with(AcceptElementSources)
            .with(LowerConversions)
            .with(TraitDicts)
            .with(EraseOwnership)
            .with(ThrowErrors)
            .with(InferEmptyLists)
            .with(TagResults)
            .with(EraseTraits)
            .with(EraseCasts)
            .with(EraseNewtypes)
            .with(UnescapeIdentifiers)
            .with(OmitSkippedDefaults)
            .with(RemoveDeadHelpers)
            .with(RenameShadowed)
            .run(m, &mut |_, _| {});
    }

    fn class(name: &str, fields: Vec<(&str, Ty)>, methods: Vec<Func>) -> (String, Class) {
        (
            name.into(),
            Class {
                name: name.into(),
                generics: Vec::new(),
                fields: fields.into_iter().map(|(n, t)| (n.into(), t)).collect(),
                methods,
                trait_impls: BTreeMap::new(),
            },
        )
    }

    fn en(name: &str, variants: Vec<Variant>, methods: Vec<Func>) -> (String, Enum) {
        (
            name.into(),
            Enum {
                name: name.into(),
                variants,
                methods,
            },
        )
    }

    fn int(i: i64) -> Expr {
        Expr::typed(K::Lit(Lit::Int(i)), Ty::Int("u64"))
    }

    fn call(callee: Callee, recv: Option<Expr>, args: Vec<Expr>) -> Expr {
        Expr::new(K::Call {
            callee,
            recv: recv.map(Expr::boxed),
            args,
        })
    }

    fn ret(e: Expr) -> Expr {
        Expr::new(K::Return(Some(e.boxed())))
    }

    fn let_(name: &str, value: Expr) -> Expr {
        Expr::new(K::Let {
            name: name.into(),
            value: Some(value.boxed()),
        })
    }

    fn variant(en: &str, var: &str, inner: Vec<Pat>) -> Pat {
        Pat::Variant {
            en: en.into(),
            var: var.into(),
            inner,
        }
    }

    mod emitter {
        use super::*;

        mod tests {
            use super::*;

            #[test]
            fn tests_should_be_a_phpunit_class_with_assertions_and_variables() {
                let php = emitted_tests(
                    "pub struct Root;",
                    "#[test]\nfn t() { assert_eq!(1, 1); }",
                    &[],
                );

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nfinal class Suite extends \\PHPUnit\\Framework\\TestCase {\n    public function testT(): void {\n        $this->assertEquals(1, 1);\n    }\n}\n"
                );
            }

            #[test]
            fn tests_should_emit_the_builder_calls_and_data_types() {
                let php = emitted_tests(
                    r#"pub struct Root { pub q: Q, pub a: A, pub v: V, pub e: E }
pub struct Q { pub n: u8 }
pub enum E { X }
pub struct A;
pub struct V;
impl<T: Into<V>> From<(T, T)> for A {
    fn from(v: (T, T)) -> Self { A {} }
}
impl From<u8> for V {
    fn from(v: u8) -> Self { V {} }
}
impl E {
    pub fn get(&self) -> u8 { 1 }
}
impl Root {
    pub fn new() -> Root { Root { q: Q { n: 1 }, a: A {}, v: V {}, e: E::X } }
    pub fn q(&self) -> Q { Q { n: self.q.n } }
}"#,
                    r#"use c::Root;
#[test]
fn first() {
    let r = Root::new();
    assert_eq!(r.q(), c::Q { n: 1 });
}
#[test]
fn second() {
    let a: c::A = (1, 2).into();
    let n = c::E::X.get();
    panic!("p");
}"#,
                    &["Q", "E"],
                );

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nfinal class Suite extends \\PHPUnit\\Framework\\TestCase {\n    public function testFirst(): void {\n        $r = Root::new();\n        $this->assertEquals(new Q(n: 1), $r->q());\n    }\n\n    public function testSecond(): void {\n        $this->expectNotToPerformAssertions();\n        $a = into_A([1, 2]);\n        $n = E_get(E::X);\n        throw new \\RuntimeException('p');\n    }\n}\n"
                );
                assert_eq!(php.unsupported, Vec::<String>::new());
            }

            #[test]
            fn tests_should_build_the_variants_of_the_normalized_enums_through_their_constructors()
            {
                let php = emitted_tests(
                    r#"pub struct Root { pub v: V, pub w: W }
pub enum V { Id(u64), Name(String), None }
pub enum W { P(u8) }
impl From<u64> for V {
    fn from(id: u64) -> Self { V::Id(id) }
}
impl Root {
    pub fn new() -> Root { Root { v: V::None, w: W::P(0) } }
    pub fn id(&self, v: impl Into<V>) -> V { v.into() }
}"#,
                    r#"use c::Root;
use c::V;
#[test]
fn t() {
    let r = Root::new();
    assert_eq!(r.id(V::Id(1)), V::Id(1));
    assert_ne!(r.id(V::Name("a".to_string())), V::None);
    let w = c::W::P(1);
}"#,
                    &["V", "W"],
                );

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nfinal class Suite extends \\PHPUnit\\Framework\\TestCase {\n    public function testT(): void {\n        $r = Root::new();\n        $this->assertEquals(V::Id(1), $r->id(V::Id(1)));\n        $this->assertNotEquals(V::None(), $r->id(V::Name('a')));\n        $w = W::P(1);\n    }\n}\n"
                );
                assert!(php.unsupported.is_empty());
            }

            #[test]
            fn tests_should_emit_the_methods_of_the_options_lists_and_strings() {
                let php = emitted_tests(
                    "pub struct Root;",
                    r#"#[test]
fn checks() {
    let o: Option<u64> = Some(1);
    let mut v: Vec<u64> = vec![2, 1];
    let a = o.unwrap();
    assert!(o.is_some());
    assert!(!o.is_none());
    let d = o.map(|x| x + 1);
    let f = v.iter().find(|x| **x == 1);
    assert!(v.iter().any(|x| *x == 1));
    assert!(v.iter().all(|x| *x > 0));
    v.sort_by_key(|x| *x);
    let r = v.remove(0);
    let u = percent_encoding::utf8_percent_encode("a b", percent_encoding::NON_ALPHANUMERIC).to_string();
    assert_ne!(1, 2);
}"#,
                    &[],
                );

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nfinal class Suite extends \\PHPUnit\\Framework\\TestCase {\n    public function testChecks(): void {\n        $o = 1;\n        $v = [2, 1];\n        $a = ($o ?? throw new \\RuntimeException('called `Option::unwrap()` on a `None` value'));\n        $this->assertTrue(($o !== null));\n        $this->assertTrue(!($o === null));\n        $d = (fn($some) => $some === null ? null : (fn($x) => $x + 1)($some))($o);\n        $f = (array_values(array_filter($v, fn($x) => $x === 1))[0] ?? null);\n        $this->assertTrue(count(array_filter($v, fn($x) => $x === 1)) > 0);\n        $this->assertTrue(count(array_filter($v, fn($x) => $x > 0)) === count($v));\n        usort($v, fn($a, $b) => (fn($x) => $x)($a) <=> (fn($x) => $x)($b));\n        $r = array_splice($v, 0, 1)[0];\n        $u = rawurlencode('a b');\n        $this->assertNotEquals(2, 1);\n    }\n}\n"
                );
                assert_eq!(php.unsupported, Vec::<String>::new());
            }

            #[test]
            fn tests_should_escape_single_quotes_and_backslashes_in_php_strings() {
                assert_eq!(escape_php("hello"), "hello");
                assert_eq!(escape_php("it's"), "it\\'s");
                assert_eq!(escape_php("a\\b"), "a\\\\b");
                assert_eq!(escape_php("a\\'b"), "a\\\\\\'b");
            }

            #[test]
            fn tests_should_emit_the_suites_as_flat_camel_case_methods() {
                let (mut m, _) = suite(
                    "pub struct Root;\nimpl Root { pub fn new() -> Root { Root } }",
                    SUITE,
                );
                route_passes(&mut m);
                m.tests.rotate_left(1);

                let php =
                    Emitter::new(&m, &config()).tests("Routes", "", &[("api", ""), ("glue", "")]);

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\n/**\n * @template E of \\Throwable\n * @param class-string<E> $error\n * @return E\n */\nfunction unwrap_err(callable $call, string $error): \\Throwable\n{\n    try {\n        $call();\n    } catch (\\Throwable $e) {\n        if ($e instanceof $error) {\n            return $e;\n        }\n\n        throw $e;\n    }\n\n    throw new \\RuntimeException('called `Result::unwrap_err()` on an `Ok` value');\n}\n\nfinal class Routes extends \\PHPUnit\\Framework\\TestCase {\n    public function testLoginLogsIn(): void {\n        $server = Server::new();\n        $status = $server->api->login();\n        $name = next_name('user');\n        $agent = Helpers::agent();\n        $pair = unsupported();\n        $port = unsupported();\n        $this->assertNotEquals(0, $status);\n    }\n\n    public function testLoginFails(): void {\n        $server = Server::new();\n        $status = unwrap_err(fn() => $server->api->fail(), ApiError::class)->status;\n        $code = unwrap_err(fn() => $server->api->ping(), ApiError::class)->status;\n        $root = Root::new();\n        $this->assertTrue($server->address() === '');\n    }\n\n    public function testLogoutLogsOut(): void {\n        $server = Server::new();\n        $this->assertNotEquals('admin', $server->dir);\n    }\n\n    public function testStatus(): void {\n        $this->markTestSkipped('needs a server');\n    }\n}\n"
                );
                assert_eq!(
                    php.unsupported,
                    [
                        "login::logs_in: `/* unsupported: unknown function `Pair` */`",
                        "login::logs_in: `/* unsupported: unknown path `PORT` */`",
                    ]
                );
            }

            #[test]
            fn tests_should_require_the_module_and_the_glue_once() {
                let (mut m, errors) = tested("pub struct Root;", &[], "#[test]\nfn t() {}", &[]);
                assert_eq!(errors, Vec::<String>::new());
                passes(&mut m);

                let php = Emitter::new(&m, &config()).tests(
                    "Suite",
                    "m.php",
                    &[("glue", "g.php"), ("same", "m.php"), ("none", "")],
                );

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nrequire_once __DIR__ . '/m.php';\nrequire_once __DIR__ . '/g.php';\n\nfinal class Suite extends \\PHPUnit\\Framework\\TestCase {\n    public function testT(): void {\n        $this->expectNotToPerformAssertions();\n    }\n}\n"
                );
            }

            #[test]
            fn tests_should_emit_the_dictionaries_of_the_test_types_as_constants_before_the_class()
            {
                let (tests, module) = with_test_dict(Vec::new());

                assert_eq!(
                    tests.code,
                    "<?php\n// header\n\nnamespace Test;\n\nfinal class _S_Refl implements Refl {\n    public function s(): int {\n        return 2;\n    }\n}\n\nconst S_Refl = new _S_Refl();\n\nfinal class Suite extends \\PHPUnit\\Framework\\TestCase {\n    public function testT(): void {\n        $this->assertEquals(2, Root::new()->stat(S_Refl));\n    }\n}\n"
                );
                assert_eq!(tests.unsupported, Vec::<String>::new());
                assert!(!module.code.contains("S_Refl"));
            }

            #[test]
            fn tests_should_narrow_optional_dictionary_methods_returning_some() {
                let optional = |name, inner, value: Option<Expr>| {
                    let ty = Ty::Option(Box::new(inner));
                    let variant = if value.is_some() { "Some" } else { "None" };
                    let value = Expr::variant("Option", variant, value);
                    Func::new(name, Vec::new(), ty, vec![ret(value)])
                };
                let (name, mut fixture) = class("S", Vec::new(), Vec::new());
                fixture.trait_impls.insert(
                    "Refl".into(),
                    vec![
                        optional("present", Ty::Int("u8"), Some(int(2))),
                        optional("absent", Ty::Int("u8"), None),
                        optional("unit", Ty::Unit, Some(Expr::new(K::Lit(Lit::Unit)))),
                    ],
                );
                let module = Module {
                    classes: [(name.clone(), fixture)].into(),
                    test_types: [name.clone()].into(),
                    dicts: [("Refl".into(), name)].into(),
                    ..Module::default()
                };
                let tests = Emitter::new(&module, &config()).tests("Suite", "", &[]);

                assert!(
                    tests.code.contains("function present(): int {"),
                    "{}",
                    tests.code
                );
                assert!(
                    tests.code.contains("function absent(): int|null {"),
                    "{}",
                    tests.code
                );
                assert!(
                    tests.code.contains("function unit(): mixed {"),
                    "{}",
                    tests.code
                );
            }

            #[test]
            fn tests_should_report_a_method_of_a_test_type_dictionary_with_a_receiver() {
                let mut r = Func::new("r", Vec::new(), Ty::Int("u8"), vec![int(1)]);
                r.recv = Some(Recv::Ref);

                let (tests, _) = with_test_dict(vec![r]);

                assert_eq!(
                    tests.unsupported,
                    ["S_Refl: `the method `r` with a receiver`"]
                );
            }

            /// The tests and the module of a builder passing the dictionary of
            /// the test type `S` implementing `s` and the `extra` methods.
            fn with_test_dict(extra: Vec<Func>) -> (Php, Php) {
                let (mut m, errors) = tested(
                    r#"
                    pub trait Refl {
                        fn r(&self) -> u8;
                        fn s() -> u8;
                    }
                    pub struct F(Vec<(u8, u8)>);
                    impl Refl for F {
                        fn r(&self) -> u8 {
                            1
                        }
                        fn s() -> u8 {
                            2
                        }
                    }
                    pub struct Root;
                    impl Root {
                        pub fn new() -> Root {
                            Root {}
                        }
                        pub fn both<R: Refl>(self, r: R) -> u8 {
                            r.r() + R::s()
                        }
                        pub fn stat<R: Refl>(self) -> u8 {
                            R::s()
                        }
                    }
                    "#,
                    &["Refl"],
                    "use c::Root;\nstruct S;\n#[test]\nfn t() { assert_eq!(Root::new().stat::<S>(), 2); }",
                    &[],
                );
                assert_eq!(errors, Vec::<String>::new());
                let mut impls = vec![Func::new("s", Vec::new(), Ty::Int("u8"), vec![int(2)])];
                impls.extend(extra);
                m.classes
                    .get_mut("S")
                    .unwrap()
                    .trait_impls
                    .insert("Refl".into(), impls);
                passes(&mut m);

                (
                    Emitter::new(&m, &config()).tests("Suite", "", &[]),
                    Emitter::new(&m, &config()).module(),
                )
            }

            #[test]
            fn tests_should_skip_the_ignored_tests() {
                let php = emitted_tests(
                    "pub struct Root;",
                    "#[test]\n#[ignore]\nfn t() {}\n#[test]\n#[ignore = \"slow\"]\nfn u() {}",
                    &[],
                );

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nfinal class Suite extends \\PHPUnit\\Framework\\TestCase {\n    public function testT(): void {\n        $this->markTestSkipped('ignored');\n    }\n\n    public function testU(): void {\n        $this->markTestSkipped('slow');\n    }\n}\n"
                );
            }
        }

        mod module {
            use super::*;

            #[test]
            fn module_should_lowercase_the_ascii_letters() {
                let out = emitted(
                    r#"
                    pub struct Root;
                    impl Root {
                        pub fn f(&self, s: &str) -> String {
                            s.to_ascii_lowercase()
                        }
                    }
                    "#,
                    &[],
                    &[],
                );

                assert!(out.unsupported.is_empty());
                assert_eq!(
                    out.code,
                    "<?php\n// header\n\nnamespace Test;\n\nclass Root {\n    public function f(string $s): string {\n        return strtolower($s);\n    }\n}\n\n"
                );
            }

            #[test]
            fn module_should_trim_the_end_matches_of_a_single_character() {
                let out = emitted(
                    r#"
                    pub struct Root;
                    impl Root {
                        pub fn f(&self, s: &str) -> String {
                            let a = s.trim_end_matches('/');
                            let b = s.trim_end_matches('x');
                            let c = s.trim_end_matches("ab");
                            let d = s.trim_end_matches(s);
                            let e = s.trim_end_matches('\n');
                            let f = s.trim_end_matches('é');
                            format!("{a}{b}{c}{d}{e}{f}")
                        }
                    }
                    "#,
                    &[],
                    &[],
                );

                assert_eq!(
                    out.unsupported,
                    vec![
                        String::from(
                            "f: `trim_end_matches of other than a printable ASCII character literal`"
                        );
                        4
                    ]
                );
                assert_eq!(
                    out.code,
                    "<?php\n// header\n\nnamespace Test;\n\nclass Root {\n    public function f(string $s): string {\n        $a = rtrim($s, '/');\n        $b = rtrim($s, 'x');\n        $c = unsupported();\n        $d = unsupported();\n        $e = unsupported();\n        $f = unsupported();\n        return $a . $b . $c . $d . $e . $f;\n    }\n}\n\n"
                );
            }

            #[test]
            fn module_should_emit_the_strings_struct_variants_dicts_loops_and_checked_values() {
                let list = |t: Ty| Ty::List(Box::new(t));
                let x = Ty::named("X");
                let b = Expr::local("b", Ty::Bool);
                let n = Expr::local("n", Ty::named("N"));
                let l = Expr::local("l", list(Ty::Int("u64")));
                let s = Expr::local("s", Ty::named("S"));
                let v = |t: Ty| Expr::local("v", t);
                let closure = |params: &[&str], body: Vec<Expr>| {
                    Expr::new(K::Closure {
                        params: params.iter().map(|p| (*p).to_owned()).collect(),
                        body,
                    })
                };
                let binary = |op: &'static str, l: Expr, r: Expr| {
                    Expr::new(K::Binary {
                        op,
                        l: l.boxed(),
                        r: r.boxed(),
                    })
                };
                let construct = |class: &str, field: &str, value: Expr| {
                    Expr::new(K::Construct {
                        class: class.into(),
                        fields: vec![(field.into(), value)],
                    })
                };
                let str_ = |s: &str| Expr::typed(K::Lit(Lit::Str(s.into())), Ty::Str);
                let body = vec![
                    str_("a\"\\$\n\t\0b"),
                    Expr::typed(K::Format(vec![str_("x"), b.clone()]), Ty::Str),
                    Expr::typed(
                        K::Variant {
                            en: "S".into(),
                            var: "V".into(),
                            payload: Some(construct("V", "a", int(1)).boxed()),
                        },
                        Ty::named("S"),
                    ),
                    Expr::new(K::Payload {
                        base: s.clone().boxed(),
                        en: "S".into(),
                        var: "V".into(),
                    }),
                    construct("Tt", "a", int(1)),
                    construct("N", "0", str_("n")),
                    call(
                        Callee::Trait {
                            trait_: "Tr".into(),
                            name: "add".into(),
                            types: Vec::new(),
                        },
                        Some(Expr::new(K::Path(vec!["C_Tr".into()]))),
                        vec![int(3)],
                    ),
                    construct("D", "a", int(1)).field("a", Ty::Int("u64")),
                    binary("-", binary("+", int(1), int(2)), int(3)),
                    binary("+", str_("a"), str_("b")),
                    call(
                        Callee::Intrinsic(Intrinsic::Len),
                        Some(str_("t")),
                        Vec::new(),
                    ),
                    Expr::local("d", Ty::named("D")).field("0", Ty::Int("u64")),
                    binary("==", n.clone(), str_("n")),
                    binary("==", l.clone(), Expr::new(K::Array(Vec::new()))),
                    call(
                        Callee::Intrinsic(Intrinsic::UnwrapErr),
                        Some(b.clone()),
                        Vec::new(),
                    ),
                    call(
                        Callee::Intrinsic(Intrinsic::IterForEach),
                        Some(l.clone()),
                        vec![closure(&["i"], vec![Expr::local("i", Ty::Int("u64"))])],
                    ),
                    closure(
                        &[],
                        vec![
                            Expr::new(K::IfLet {
                                pat: variant(
                                    "S",
                                    "V",
                                    vec![Pat::Struct {
                                        name: "V".into(),
                                        fields: vec![
                                            ("a".into(), Pat::Bind("q".into())),
                                            ("b".into(), Pat::Wild),
                                        ],
                                    }],
                                ),
                                value: s.clone().boxed(),
                                then: vec![Expr::local("q", Ty::Int("u64"))],
                                els: None,
                            }),
                            Expr::new(K::Match {
                                value: n.clone().boxed(),
                                arms: vec![
                                    (Pat::Lit(Lit::Str("a".into())), vec![int(1)]),
                                    (Pat::Bind("m".into()), vec![Expr::local("m", Ty::Str)]),
                                ],
                            }),
                            closure(
                                &["y"],
                                vec![
                                    let_("w", Expr::local("y", Ty::Int("u64"))),
                                    Expr::local("w", Ty::Int("u64")),
                                ],
                            ),
                        ],
                    ),
                    Expr::typed(
                        K::Fields(Expr::local("o", Ty::Param("T".into())).boxed()),
                        list(Ty::Tuple(vec![x.clone(), Ty::Option(Box::new(x.clone()))])),
                    ),
                ];
                let rest = Func::new(
                    "rest",
                    vec![
                        ("b".into(), Ty::Bool),
                        ("n".into(), Ty::named("N")),
                        ("l".into(), l.ty.clone()),
                        ("s".into(), Ty::named("S")),
                        ("f".into(), Ty::Fn),
                        ("o".into(), Ty::Param("T".into())),
                    ],
                    Ty::Unit,
                    body,
                );
                let get = Func {
                    recv: Some(Recv::Ref),
                    ..Func::new(
                        "get",
                        Vec::new(),
                        Ty::Unit,
                        vec![closure(
                            &[],
                            vec![
                                let_("z", Expr::typed(K::This, Ty::named("S"))),
                                Expr::local("z", Ty::named("S")),
                            ],
                        )],
                    )
                };
                let case = |name: &str, to: &str, arms: Vec<(Ty, Pat, Expr)>| {
                    Func::new(
                        name,
                        vec![("v".into(), Ty::Into(to.into()))],
                        Ty::named(to),
                        vec![ret(Expr::new(K::TypeCase {
                            value: v(Ty::Into(to.into())).boxed(),
                            arms,
                        }))],
                    )
                };
                let bind = || Pat::Bind("v".into());
                let into_x = case(
                    "into_X",
                    "X",
                    vec![
                        (
                            Ty::Int("u64"),
                            bind(),
                            Expr::variant("X", "P", Some(v(Ty::Int("u64")))),
                        ),
                        (Ty::named("N"), bind(), v(Ty::Unknown)),
                        (Ty::Fn, bind(), Expr::local("value", Ty::Unknown)),
                        (Ty::Into("Y".into()), bind(), v(Ty::Unknown)),
                        (x.clone(), bind(), v(x.clone())),
                    ],
                );
                let into_y = case("into_Y", "Y", vec![(Ty::Str, bind(), v(Ty::Str))]);
                let impl_ = |name: &str| {
                    Func::new(
                        name,
                        vec![("n".into(), Ty::Int("u64"))],
                        Ty::Int("u64"),
                        vec![ret(Expr::local("n", Ty::Int("u64")))],
                    )
                };
                let m = Module {
                    root: "Root".into(),
                    builders: vec!["Root".into()],
                    classes: [
                        class("Root", Vec::new(), vec![rest]),
                        class("D", vec![("a", Ty::Int("u64"))], Vec::new()),
                        (
                            "C".to_owned(),
                            Class {
                                trait_impls: [("Tr".to_owned(), vec![impl_("add"), impl_("sub")])]
                                    .into_iter()
                                    .collect(),
                                ..class("C", Vec::new(), Vec::new()).1
                            },
                        ),
                    ]
                    .into_iter()
                    .collect(),
                    enums: [
                        en(
                            "S",
                            vec![Variant::Struct(
                                "V".into(),
                                vec![("a".into(), Ty::Int("u64"))],
                            )],
                            vec![get],
                        ),
                        en(
                            "X",
                            vec![Variant::Tuple("P".into(), Ty::Int("u64"))],
                            Vec::new(),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                    functions: vec![into_x, into_y],
                    dicts: [("Tr".to_owned(), "C".to_owned())].into_iter().collect(),
                    newtypes: [("N".to_owned(), Ty::Str)].into_iter().collect(),
                    test_types: ["Tt".to_owned()].into_iter().collect(),
                    ..Module::default()
                };

                let php = Emitter::new(&m, &config()).module();

                assert_eq!(php.unsupported, Vec::<String>::new());
                assert_eq!(php.notes, Vec::<String>::new());
                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\n/**\n * @param object|array<mixed> $value\n * @return array<array{string, mixed}>\n */\nfunction entries(object|array $value): array\n{\n    $entries = [];\n\n    foreach (is_object($value) ? get_object_vars($value) : $value as $k => $v) {\n        $entries[] = [(string) $k, $v];\n    }\n\n    return $entries;\n}\n\n/**\n * @template E of \\Throwable\n * @param class-string<E> $error\n * @return E\n */\nfunction unwrap_err(callable $call, string $error): \\Throwable\n{\n    try {\n        $call();\n    } catch (\\Throwable $e) {\n        if ($e instanceof $error) {\n            return $e;\n        }\n\n        throw $e;\n    }\n\n    throw new \\RuntimeException('called `Result::unwrap_err()` on an `Ok` value');\n}\n\nfinal class C_Tr {\n    public static function add(int $n): int {\n        return $n;\n    }\n\n    public static function sub(int $n): int {\n        return $n;\n    }\n}\n\n/**\n * @phpstan-assert-if-true int|string|callable|X $v\n */\nfunction is_into_X(mixed $v): bool {\n    return (is_int($v)) || (is_string($v)) || ($v instanceof X) || (is_into_Y($v)) || (true);\n}\n\nfunction into_X(int|string|callable|X $v): X {\n    if (is_int($v)) {\n        return X::P($v);\n    }\n    if (is_string($v)) {\n        return $v;\n    }\n    if ($v instanceof X) {\n        return $v;\n    }\n    if (is_into_Y($v)) {\n        /** @var string $value */\n        $value = $v;\n        return $value;\n    }\n    /** @var callable $value0 */\n    $value0 = $v;\n    return $value;\n}\n\nfunction try_into_X(mixed $v): X {\n    if (is_into_X($v)) {\n        return into_X($v);\n    }\n\n    throw new \\InvalidArgumentException('no X of ' . get_debug_type($v));\n}\n\n/**\n * @phpstan-assert-if-true string $v\n */\nfunction is_into_Y(mixed $v): bool {\n    return (is_string($v));\n}\n\nfunction into_Y(string $v): mixed {\n    /** @var string $value */\n    $value = $v;\n    return $value;\n}\n\nfunction S_get(S $self): void {\n    function () use (&$self) {\n        $z = $self;\n        $z;\n    };\n}\n\nclass Root {\n    /**\n     * @param array<int> $l\n     */\n    public static function rest(bool $b, string $n, array $l, S $s, callable $f, mixed $o): void {\n        \"a\\\"\\\\\\$\\n\\t\\u{0}b\";\n        'x' . ($b ? 'true' : 'false');\n        S::V(a: 1);\n        $s;\n        (object) ['a' => 1];\n        'n';\n        C_Tr::add(3);\n        (new D(a: 1))->a;\n        (1 + 2) - 3;\n        'a' . 'b';\n        strlen('t');\n        $d->_0;\n        $n === 'n';\n        $l == [];\n        unwrap_err(fn() => $b, \\Throwable::class);\n        foreach ($l as $i) {\n            $i;\n        }\n        function () use (&$n, &$s) {\n            if ($s instanceof S_V) {\n                $q = $s->a;\n                $q;\n            }\n            if ($n === 'a') {\n                1;\n            } else {\n                $m = $n;\n                $m;\n            }\n            function ($y) {\n                $w = $y;\n                $w;\n            };\n        };\n        array_map(fn($e) => [try_into_X($e[0]), $e[1] === null ? null : try_into_X($e[1])], entries($o));\n    }\n}\n\n"
                );
            }

            #[test]
            fn module_should_emit_the_expressions_and_statements_of_the_builder_methods() {
                let list = |t: Ty| Ty::List(Box::new(t));
                let b = Expr::local("b", Ty::Bool);
                let l = Expr::local("l", list(Ty::Option(Box::new(Ty::Int("u64")))));
                let e = Expr::local("e", Ty::named("E"));
                let t = Expr::local("t", Ty::Tuple(vec![Ty::Int("u64"), Ty::Str]));
                let intrinsic = |i: Intrinsic, args: Vec<Expr>| {
                    call(Callee::Intrinsic(i), Some(l.clone()), args)
                };
                let d = |ty: Ty| {
                    Expr::typed(
                        K::Construct {
                            class: "D".into(),
                            fields: vec![("a".into(), int(1))],
                        },
                        ty,
                    )
                };
                let if_ = |cond: Expr, then: Vec<Expr>, els: Option<Vec<Expr>>| {
                    Expr::new(K::If {
                        cond: cond.boxed(),
                        then,
                        els,
                    })
                };
                let match_ = |arms: Vec<(Pat, Vec<Expr>)>| {
                    Expr::new(K::Match {
                        value: e.clone().boxed(),
                        arms,
                    })
                };
                let if_let = |pat: Pat, then: Vec<Expr>| {
                    Expr::new(K::IfLet {
                        pat,
                        value: e.clone().boxed(),
                        then,
                        els: None,
                    })
                };
                let while_ = |body: Vec<Expr>| {
                    Expr::new(K::While {
                        cond: b.clone().boxed(),
                        body,
                    })
                };
                let not = |v: Expr| Expr::new(K::Not(v.boxed()));
                let neq = Expr::new(K::Binary {
                    op: "!=",
                    l: b.clone().boxed(),
                    r: Expr::new(K::Lit(Lit::Bool(true))).boxed(),
                });
                let x = Expr::local("x", Ty::Unknown);
                let body = vec![
                    Expr::new(K::Lit(Lit::Float(1.5))),
                    Expr::new(K::Lit(Lit::Unit)),
                    Expr::new(K::Lit(Lit::Bool(true))),
                    Expr::variant("E", "A", None),
                    t.clone().field("0", Ty::Int("u64")),
                    e.clone().field("0", Ty::Int("u64")),
                    Expr::local("root", Ty::named("Root")).field("0", Ty::Int("u64")),
                    Expr::new(K::Payload {
                        base: e.clone().boxed(),
                        en: "E".into(),
                        var: "B".into(),
                    }),
                    Expr::new(K::Index {
                        base: l.clone().boxed(),
                        index: int(0).boxed(),
                    }),
                    not(neq.clone()),
                    not(intrinsic(Intrinsic::IsEmpty, Vec::new())),
                    not(b.clone()),
                    let_("y", if_(b.clone(), vec![ret(int(1))], Some(vec![int(2)]))),
                    Expr::new(K::Closure {
                        params: vec!["x".into()],
                        body: vec![let_("z", x.clone()), ret(x.clone())],
                    }),
                    Expr::new(K::Closure {
                        params: Vec::new(),
                        body: vec![d(Ty::named("D"))],
                    }),
                    Expr::new(K::Ident("unresolved".into())),
                    call(
                        Callee::Member {
                            class: "E".into(),
                            name: "f".into(),
                            types: Vec::new(),
                        },
                        Some(e.clone()),
                        vec![int(1)],
                    ),
                    call(
                        Callee::Member {
                            class: "E".into(),
                            name: "g".into(),
                            types: Vec::new(),
                        },
                        Some(e.clone()),
                        Vec::new(),
                    ),
                    call(
                        Callee::Static {
                            class: "Root".into(),
                            name: "new".into(),
                        },
                        None,
                        vec![int(1)],
                    ),
                    call(Callee::Extern("ext".into()), None, vec![int(1)]),
                    call(Callee::Path(vec!["p".into()], Vec::new()), None, Vec::new()),
                    call(Callee::Method("m".into(), Vec::new()), None, Vec::new()),
                    intrinsic(
                        Intrinsic::Map,
                        vec![Expr::new(K::Closure {
                            params: vec!["x".into()],
                            body: vec![x.clone()],
                        })],
                    ),
                    intrinsic(Intrinsic::Pop, Vec::new()),
                    intrinsic(Intrinsic::LastMut, Vec::new()),
                    intrinsic(Intrinsic::Len, Vec::new()),
                    intrinsic(Intrinsic::Extend, vec![l.clone()]),
                    intrinsic(Intrinsic::Reserve, vec![int(1)]),
                    intrinsic(Intrinsic::UnwrapOrDefault, vec![int(0)]),
                    intrinsic(
                        Intrinsic::Expect,
                        vec![Expr::new(K::Lit(Lit::Str("e".into())))],
                    ),
                    intrinsic(Intrinsic::MemTake, Vec::new()),
                    Expr::typed(K::Fields(l.clone().boxed()), Ty::Int("u8")),
                    Expr::typed(K::Fields(l.clone().boxed()), list(Ty::Int("u8"))),
                    Expr::typed(K::Fields(l.clone().boxed()), list(Ty::Tuple(vec![Ty::Str]))),
                    let_("r", int(1)),
                    Expr::new(K::Assign {
                        place: Expr::local("r", Ty::Int("u64")).boxed(),
                        value: int(2).boxed(),
                    }),
                    let_("a", Expr::typed(K::Array(Vec::new()), list(Ty::Int("u64")))),
                    let_("u", Expr::typed(K::Array(Vec::new()), list(Ty::Unknown))),
                    let_("c", d(Ty::named("D"))),
                    let_("cu", d(Ty::Unknown)),
                    let_(
                        "v",
                        Expr::typed(Expr::variant("E", "B", Some(int(1))).k, Ty::named("E")),
                    ),
                    Expr::new(K::Let {
                        name: "n".into(),
                        value: None,
                    }),
                    if_(Expr::new(K::Lit(Lit::Bool(true))), vec![int(3)], None),
                    if_(b.clone(), vec![int(4)], Some(Vec::new())),
                    if_(
                        b.clone(),
                        vec![int(5)],
                        Some(vec![match_(vec![(Pat::Wild, vec![int(6)])])]),
                    ),
                    if_(
                        b.clone(),
                        vec![int(7)],
                        Some(vec![if_(neq.clone(), vec![int(8)], None)]),
                    ),
                    if_let(variant("E", "A", Vec::new()), vec![int(9)]),
                    if_let(
                        variant("E", "B", vec![Pat::Bind("p".into())]),
                        vec![ret(Expr::local("p", Ty::Int("u64")))],
                    ),
                    if_let(Pat::Bind("q".into()), vec![int(10)]),
                    while_(Vec::new()),
                    while_(vec![int(11)]),
                    match_(vec![
                        (variant("E", "A", Vec::new()), vec![int(12)]),
                        (Pat::Lit(Lit::Int(1)), vec![int(13)]),
                        (
                            Pat::Bind("w".into()),
                            vec![ret(Expr::local("w", Ty::named("E")))],
                        ),
                    ]),
                    match_(vec![
                        (variant("E", "A", Vec::new()), vec![int(14)]),
                        (variant("E", "B", vec![Pat::Wild]), vec![int(15)]),
                    ]),
                    ret(Expr::new(K::Lit(Lit::Unit))),
                ];
                let refl = |name: &str| Generic {
                    name: name.into(),
                    bounds: vec![("Refl".into(), None)],
                };
                let exprs = Func {
                    generics: vec![
                        refl("T"),
                        refl("Erased"),
                        Generic {
                            name: "P".into(),
                            bounds: vec![("Other".into(), None)],
                        },
                    ],
                    recv: Some(Recv::Value),
                    ..Func::new(
                        "exprs",
                        vec![
                            ("b".into(), Ty::Bool),
                            ("l".into(), l.ty.clone()),
                            ("e".into(), Ty::named("E")),
                            ("t".into(), t.ty.clone()),
                            ("s".into(), Ty::SelfTy),
                            ("o".into(), Ty::Option(Box::new(Ty::Param("T".into())))),
                            ("r".into(), Ty::Ref(Box::new(Ty::Int("u8")))),
                            ("n".into(), Ty::Named("D".into(), vec![Ty::Int("u8")])),
                            (
                                "dict".into(),
                                Ty::Dict("Refl".into(), Box::new(Ty::Param("U".into()))),
                            ),
                            ("x".into(), Ty::Param("T".into())),
                            ("pp".into(), Ty::Param("P".into())),
                        ],
                        Ty::Unit,
                        body,
                    )
                };
                let m = Module {
                    root: "Root".into(),
                    builders: vec!["Root".into()],
                    classes: [
                        class(
                            "Root",
                            Vec::new(),
                            vec![
                                exprs,
                                Func::new("new", Vec::new(), Ty::named("Root"), Vec::new()),
                            ],
                        ),
                        class("D", vec![("a", Ty::Int("u64"))], Vec::new()),
                    ]
                    .into_iter()
                    .collect(),
                    enums: [en(
                        "E",
                        vec![
                            Variant::Unit("A".into()),
                            Variant::Tuple("B".into(), Ty::Int("u64")),
                        ],
                        Vec::new(),
                    )]
                    .into_iter()
                    .collect(),
                    traits: [(
                        "Refl".to_owned(),
                        vec![
                            Func {
                                recv: Some(Recv::Ref),
                                ..Func::new(
                                    "keys",
                                    vec![("n".into(), Ty::Int("u64"))],
                                    Ty::SelfTy,
                                    Vec::new(),
                                )
                            },
                            Func::new(
                                "make",
                                vec![("n".into(), Ty::Int("u64"))],
                                Ty::SelfTy,
                                Vec::new(),
                            ),
                        ],
                    )]
                    .into_iter()
                    .collect(),
                    ..Module::default()
                };

                let php = Emitter::new(&m, &config()).module();

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\ninterface Refl {\n    public function make(int $n): mixed;\n}\n\nclass Root {\n    /**\n     * @param array<int|null> $l\n     * @param array{int, string} $t\n     * @param object|array<string, mixed>|null $o\n     * @param object|array<string, mixed> $x\n     */\n    public function exprs(bool $b, array $l, E $e, array $t, mixed $s, object|array|null $o, int $r, D $n, Refl $dict, object|array $x, mixed $pp): void {\n        1.5;\n        true;\n        E::A();\n        $t[0];\n        $e[0];\n        $root->_0;\n        $e->value;\n        $l[0];\n        !($b !== true);\n        !(count($l) === 0);\n        !$b;\n        $y = ($b ? 1 : 2);\n        function ($x) {\n            $z = $x;\n            return $x;\n        };\n        fn() => new D(a: 1);\n        unsupported();\n        E_f($e, 1);\n        E_g($e);\n        Root::new(1);\n        ext(1);\n        unsupported();\n        unsupported();\n        array_map(fn($x) => $x, $l);\n        array_pop($l);\n        ($l[count($l) - 1] ?? null);\n        count($l);\n        array_push($l, ...$l);\n        ($l ?? 0);\n        ($l ?? throw new \\RuntimeException('e'));\n        unsupported();\n        unsupported();\n        unsupported();\n        unsupported();\n        $r = 1;\n        $r = 2;\n        $a = [];\n        $u = [];\n        $c = new D(a: 1);\n        $cu = new D(a: 1);\n        $v = E::B(1);\n        $n = null;\n        3;\n        if ($b) {\n            4;\n        }\n        if ($b) {\n            5;\n        } else {\n            6;\n        }\n        if ($b) {\n            7;\n        } elseif ($b !== true) {\n            8;\n        }\n        if ($e instanceof E_A) {\n            9;\n        }\n        if ($e instanceof E_B) {\n            $p = $e->value;\n            return $p;\n        }\n        if (true) {\n            10;\n        }\n        while ($b) {\n        }\n        while ($b) {\n            11;\n        }\n        if ($e instanceof E_A) {\n            12;\n        } elseif ($e === 1) {\n            13;\n        } else {\n            $w = $e;\n            return $w;\n        }\n        if ($e instanceof E_A) {\n            14;\n        } else {\n            15;\n        }\n        return null;\n    }\n\n    public static function new(): Root {\n    }\n}\n\n"
                );
                assert_eq!(php.notes, Vec::<String>::new());
                assert_eq!(
                    php.unsupported,
                    [
                        "exprs: `unresolved/*unresolved*/`",
                        "exprs: `Path([\"p\"], [])`",
                        "exprs: `Method(\"m\", [])`",
                        "exprs: `MemTake`",
                        "exprs: `u8`",
                        "exprs: `Vec<u8>`",
                        "exprs: `Vec<(str)>`"
                    ]
                );
            }

            #[test]
            fn module_should_emit_a_guard_per_runtime_representation_and_the_constructors_and_data_methods()
             {
                let v = |t: Ty| Expr::local("v", t);
                let bind = || Pat::Bind("v".into());
                let p = |e: Expr| Expr::typed(Expr::variant("X", "P", Some(e)).k, Ty::named("X"));
                let list = |t: Ty| Ty::List(Box::new(t));
                let case = |name: &str, to: &str, arms: Vec<(Ty, Pat, Expr)>| {
                    Func::new(
                        name,
                        vec![("v".into(), Ty::Into(to.into()))],
                        Ty::named(to),
                        vec![ret(Expr::new(K::TypeCase {
                            value: v(Ty::Into(to.into())).boxed(),
                            arms,
                        }))],
                    )
                };
                let mut into_x = case(
                    "into_X",
                    "X",
                    vec![
                        (Ty::named("X"), bind(), v(Ty::named("X"))),
                        (Ty::Bool, bind(), Expr::variant("X", "B", Some(v(Ty::Bool)))),
                        (Ty::Float, bind(), v(Ty::Float)),
                        (Ty::Int("u8"), bind(), p(v(Ty::Int("u8")))),
                        (Ty::Int("i64"), bind(), p(v(Ty::Int("i64")))),
                        (Ty::Int("i32"), bind(), p(v(Ty::Int("i32")))),
                        (Ty::Str, bind(), v(Ty::Str)),
                        (Ty::Str, bind(), v(Ty::Str)),
                        (list(Ty::Int("u64")), bind(), v(Ty::Unknown)),
                        (list(Ty::Int("i32")), bind(), v(Ty::Unknown)),
                        (
                            Ty::Tuple(vec![Ty::Str, Ty::Int("u64")]),
                            bind(),
                            v(Ty::Unknown),
                        ),
                        (list(Ty::named("U")), bind(), v(Ty::Unknown)),
                        (Ty::Into("Z".into()), bind(), v(Ty::Unknown)),
                        (Ty::Param("T".into()), bind(), v(Ty::Unknown)),
                        (Ty::named("U"), bind(), v(Ty::Unknown)),
                        (Ty::named("D"), bind(), v(Ty::Unknown)),
                        (Ty::named("Nope"), bind(), v(Ty::Unknown)),
                        (Ty::Unit, bind(), v(Ty::Unknown)),
                        (
                            Ty::named("Y"),
                            variant("Y", "P", vec![Pat::Bind("p".into())]),
                            p(Expr::local("p", Ty::Int("u64"))),
                        ),
                        (
                            Ty::named("Y"),
                            variant("Y", "Q", vec![Pat::Bind("q".into())]),
                            p(Expr::local("q", Ty::Int("u64"))),
                        ),
                        (
                            Ty::named("Y"),
                            variant("Y", "R", vec![Pat::Wild]),
                            p(int(0)),
                        ),
                    ],
                );
                into_x.generics = vec![
                    Generic {
                        name: "Other".into(),
                        bounds: Vec::new(),
                    },
                    Generic {
                        name: "T".into(),
                        bounds: vec![("Refl".into(), None)],
                    },
                ];
                let into_z = case(
                    "into_Z",
                    "Z",
                    vec![
                        (Ty::named("Z"), bind(), v(Ty::named("Z"))),
                        (list(Ty::Into("X".into())), bind(), v(Ty::Unknown)),
                        (
                            Ty::Option(Box::new(Ty::Into("X".into()))),
                            bind(),
                            v(Ty::Unknown),
                        ),
                        (
                            Ty::Tuple(vec![Ty::Into("X".into())]),
                            bind(),
                            v(Ty::Unknown),
                        ),
                    ],
                );
                let empty = Func::new("empty", Vec::new(), Ty::Unit, Vec::new());
                let returns = Func::new("returns", Vec::new(), Ty::Unit, vec![ret(int(1))]);
                let get = Func {
                    recv: Some(Recv::Ref),
                    ..Func::new(
                        "get",
                        Vec::new(),
                        Ty::Int("u64"),
                        vec![ret(
                            Expr::typed(K::This, Ty::named("D")).field("a", Ty::Int("u64"))
                        )],
                    )
                };
                let make = Func::new("make", Vec::new(), Ty::named("D"), vec![ret(int(1))]);
                let tuple = |n: &str, t: Ty| Variant::Tuple(n.into(), t);
                let m = Module {
                    classes: [
                        class("D", vec![("a", Ty::Int("u64"))], vec![get, make]),
                        (
                            "C".to_owned(),
                            Class {
                                trait_impls: [(
                                    "Tr".to_owned(),
                                    vec![Func::new(
                                        "add",
                                        vec![("n".into(), Ty::Int("u64"))],
                                        Ty::Int("u64"),
                                        vec![ret(Expr::local("n", Ty::Int("u64")))],
                                    )],
                                )]
                                .into_iter()
                                .collect(),
                                ..class("C", Vec::new(), Vec::new()).1
                            },
                        ),
                    ]
                    .into_iter()
                    .collect(),
                    enums: [
                        en(
                            "X",
                            vec![tuple("P", Ty::Int("u64")), tuple("B", Ty::Bool)],
                            Vec::new(),
                        ),
                        en(
                            "Y",
                            vec![
                                tuple("P", Ty::Int("u64")),
                                tuple("Q", Ty::Int("u64")),
                                tuple("R", Ty::Int("u64")),
                            ],
                            Vec::new(),
                        ),
                        en(
                            "U",
                            vec![Variant::Unit("A".into()), Variant::Unit("B".into())],
                            Vec::new(),
                        ),
                        en(
                            "Z",
                            vec![
                                tuple("Z1", Ty::named("X")),
                                Variant::Struct("S".into(), vec![("s".into(), Ty::Str)]),
                            ],
                            Vec::new(),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                    conversions: vec![
                        conversion("X", Ty::named("Y"), v(Ty::named("Y"))),
                        conversion("Z", Ty::Unit, v(Ty::Unit)),
                        conversion("W", Ty::named("U"), v(Ty::named("U"))),
                    ],
                    functions: vec![into_x, into_z, empty, returns],
                    dicts: [
                        ("Tr".to_owned(), "C".to_owned()),
                        ("Tr".to_owned(), "D".to_owned()),
                    ]
                    .into_iter()
                    .collect(),
                    traits: [("Refl".to_owned(), Vec::new())].into_iter().collect(),
                    ..Module::default()
                };

                let php = Emitter::new(&m, &config()).module();

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\n/**\n * @param array<mixed> $values\n * @param callable(mixed): bool $test\n */\nfunction every(array $values, callable $test): bool\n{\n    foreach ($values as $value) {\n        if (!$test($value)) {\n            return false;\n        }\n    }\n\n    return true;\n}\n\ninterface Refl {\n}\n\nfinal class C_Tr {\n    public static function add(int $n): int {\n        return $n;\n    }\n}\n\nfunction is_into_X(mixed $v): bool {\n    return (is_bool($v)) || (is_int($v)) || (is_float($v)) || (is_string($v)) || (is_array($v) && array_is_list($v) && every($v, fn(mixed $x): bool => is_int($x))) || (is_array($v) && array_is_list($v) && count($v) === 2 && is_string($v[0]) && is_int($v[1])) || (is_array($v) && array_is_list($v) && every($v, fn(mixed $x): bool => $x instanceof U)) || ($v instanceof X) || ($v instanceof U) || ($v instanceof D) || ($v instanceof Nope) || ($v instanceof Y_P) || ($v instanceof Y_Q) || ($v instanceof Y_R) || (is_into_Z($v)) || ((is_object($v) || (is_array($v) && !array_is_list($v)))) || ($v === null);\n}\n\nfunction into_X(mixed $v): X {\n    if (is_bool($v)) {\n        return X::B($v);\n    }\n    if (is_int($v)) {\n        return X::P($v);\n    }\n    if (is_float($v)) {\n        return $v;\n    }\n    if (is_string($v)) {\n        return $v;\n    }\n    if (is_array($v) && array_is_list($v) && every($v, fn(mixed $x): bool => is_int($x))) {\n        /** @var array<int> $value */\n        $value = $v;\n        return $value;\n    }\n    if (is_array($v) && array_is_list($v) && count($v) === 2 && is_string($v[0]) && is_int($v[1])) {\n        /** @var array{string, int} $value */\n        $value = $v;\n        return $value;\n    }\n    if (is_array($v) && array_is_list($v) && every($v, fn(mixed $x): bool => $x instanceof U)) {\n        /** @var array<U> $value */\n        $value = $v;\n        return $value;\n    }\n    if ($v instanceof X) {\n        return $v;\n    }\n    if ($v instanceof U) {\n        return $v;\n    }\n    if ($v instanceof D) {\n        return $v;\n    }\n    if ($v instanceof Nope) {\n        return $v;\n    }\n    if ($v instanceof Y_P) {\n        return X::P($v->value);\n    }\n    if ($v instanceof Y_Q) {\n        return X::P($v->value);\n    }\n    if ($v instanceof Y_R) {\n        return X::P(0);\n    }\n    if (is_into_Z($v)) {\n        /** @var mixed $value */\n        $value = $v;\n        return $value;\n    }\n    if ((is_object($v) || (is_array($v) && !array_is_list($v)))) {\n        /** @var object|array<string, mixed> $value */\n        $value = $v;\n        return $value;\n    }\n    /** @var null $value */\n    $value = $v;\n    return $value;\n}\n\nfunction is_into_Z(mixed $v): bool {\n    return (is_array($v) && array_is_list($v) && every($v, fn(mixed $x): bool => is_into_X($x))) || (is_array($v) && array_is_list($v) && count($v) === 1 && is_into_X($v[0])) || ($v instanceof Z) || (($v === null || is_into_X($v)));\n}\n\nfunction into_Z(mixed $v): Z {\n    if (is_array($v) && array_is_list($v) && every($v, fn(mixed $x): bool => is_into_X($x))) {\n        /** @var array<mixed> $value */\n        $value = $v;\n        return $value;\n    }\n    if (is_array($v) && array_is_list($v) && count($v) === 1 && is_into_X($v[0])) {\n        /** @var array{mixed} $value */\n        $value = $v;\n        return $value;\n    }\n    if ($v instanceof Z) {\n        return $v;\n    }\n    /** @var mixed $value */\n    $value = $v;\n    return $value;\n}\n\nfunction D_get(D $self): int {\n    return $self->a;\n}\n\nfunction D_make(): D {\n    return 1;\n}\n\n"
                );
                assert_eq!(
                    php.notes,
                    [
                        "X: `i64` has the PHP representation of an earlier arm, dropped",
                        "X: `u8` has the PHP representation of an earlier arm, dropped",
                        "X: `str` has the PHP representation of an earlier arm, dropped",
                        "X: `Vec<u64>` has the PHP representation of an earlier arm, dropped",
                    ]
                );
                assert_eq!(
                    php.unsupported,
                    [
                        "empty: `a function other than a conversion`",
                        "returns: `a function other than a conversion`"
                    ]
                );
            }

            #[test]
            fn module_should_emit_the_records_casts_wire_names_and_untyped_signatures() {
                let list = |t: Ty| Ty::List(Box::new(t));
                let t = || Ty::Param("T".into());
                let b = Expr::local("b", Ty::Bool);
                let l = Expr::local("l", list(Ty::Int("u64")));
                let o = Expr::local("o", Ty::Option(Box::new(Ty::Int("u64"))));
                let d = Expr::local("d", Ty::named("D"));
                let str_ = |s: &str| Expr::new(K::Lit(Lit::Str(s.into())));
                let intrinsic = |i: Intrinsic, recv: Expr, args: Vec<Expr>| {
                    call(Callee::Intrinsic(i), Some(recv), args)
                };
                let cast = |ty: Ty| Expr::typed(K::Cast(int(1).boxed()), ty);
                let if_ = |then: Vec<Expr>, els: Option<Vec<Expr>>| {
                    Expr::new(K::If {
                        cond: b.clone().boxed(),
                        then,
                        els,
                    })
                };
                let closure = |body: Vec<Expr>| {
                    Expr::new(K::Closure {
                        params: Vec::new(),
                        body,
                    })
                };
                let if_let = |var: &str, inner: Vec<Pat>| {
                    Expr::new(K::IfLet {
                        pat: variant("Option", var, inner),
                        value: o.clone().boxed(),
                        then: vec![ret(Expr::local("y", Ty::Int("u64")))],
                        els: None,
                    })
                };
                let body = vec![
                    Expr::new(K::Path(vec!["A".into(), "B".into()])),
                    Expr::local("x", Ty::Unknown).field("y", Ty::Unknown),
                    d.clone().field("a", Ty::Int("u64")),
                    Expr::typed(
                        K::Construct {
                            class: "D".into(),
                            fields: vec![("a".into(), int(1))],
                        },
                        Ty::named("D"),
                    ),
                    Expr::new(K::Ref(d.clone().boxed())),
                    Expr::new(K::Deref(d.clone().boxed())),
                    cast(Ty::Int("u8")),
                    cast(Ty::Float),
                    cast(Ty::Bool),
                    cast(Ty::Str),
                    cast(Ty::Unknown),
                    Expr::new(K::Format(Vec::new())),
                    Expr::new(K::Format(vec![
                        str_("a'b"),
                        str_(""),
                        Expr::new(K::Format(vec![Expr::local("x", Ty::Unknown)])),
                        int(1),
                    ])),
                    call(
                        Callee::Static {
                            class: "D".into(),
                            name: "make".into(),
                        },
                        None,
                        vec![int(1)],
                    ),
                    intrinsic(Intrinsic::Push, l.clone(), vec![int(1)]),
                    intrinsic(
                        Intrinsic::Push,
                        intrinsic(Intrinsic::Expect, l.clone(), vec![str_("e")]),
                        vec![int(2)],
                    ),
                    intrinsic(Intrinsic::Repeat, Expr::local("s", Ty::Str), vec![int(2)]),
                    intrinsic(
                        Intrinsic::IterForEach,
                        l.clone(),
                        vec![closure(vec![int(1)])],
                    ),
                    Expr::typed(Expr::variant("E", "B", Some(int(1))).k, Ty::named("E")),
                    Expr::variant("I", "A", None),
                    Expr::typed(
                        K::Fields(d.clone().boxed()),
                        list(Ty::Tuple(vec![Ty::Str, Ty::Unknown])),
                    ),
                    closure(vec![let_("z", int(1))]),
                    closure(vec![if_(vec![int(1)], Some(vec![int(2)]))]),
                    closure(vec![if_(vec![int(1)], None)]),
                    if_(vec![int(3)], Some(vec![int(4)])),
                    if_let("Some", vec![Pat::Bind("y".into())]),
                    if_let("None", Vec::new()),
                ];
                let method =
                    |name: &str, params: Vec<(String, Ty)>, ret: Ty, body: Vec<Expr>| Func {
                        recv: Some(Recv::Ref),
                        ..Func::new(name, params, ret, body)
                    };
                let into_k = Func::new(
                    "into_K",
                    vec![("v".into(), Ty::Into("K".into()))],
                    Ty::named("K"),
                    vec![ret(Expr::new(K::TypeCase {
                        value: Expr::local("v", Ty::Into("K".into())).boxed(),
                        arms: vec![
                            (
                                Ty::Int("u64"),
                                Pat::Bind("v".into()),
                                Expr::variant("K", "Kt", Some(Expr::local("v", Ty::Int("u64")))),
                            ),
                            (
                                Ty::named("E"),
                                variant("E", "A", Vec::new()),
                                Expr::new(K::Match {
                                    value: Expr::local("v", Ty::named("E")).boxed(),
                                    arms: vec![(Pat::Wild, vec![int(1)])],
                                }),
                            ),
                        ],
                    }))],
                );
                let wire = |tagging: Tagging, members: &[(&str, &str)]| Wire {
                    tagging,
                    members: members
                        .iter()
                        .map(|(name, wire)| {
                            (
                                (*name).to_owned(),
                                Member {
                                    name: (*wire).into(),
                                    ..Member::default()
                                },
                            )
                        })
                        .collect(),
                    ..Wire::default()
                };
                let m = Module {
                    root: "Root".into(),
                    builders: vec!["Root".into()],
                    records: ["R".to_owned()].into_iter().collect(),
                    classes: [
                        class(
                            "Root",
                            Vec::new(),
                            vec![
                                method(
                                    "rest",
                                    vec![
                                        ("b".into(), Ty::Bool),
                                        ("into".into(), Ty::Into("K".into())),
                                    ],
                                    Ty::Unit,
                                    body,
                                ),
                                method("empty", Vec::new(), Ty::Unit, Vec::new()),
                                method(
                                    "param",
                                    vec![("p".into(), t())],
                                    t(),
                                    vec![ret(Expr::local("p", t()))],
                                ),
                            ],
                        ),
                        (
                            "D".to_owned(),
                            Class {
                                trait_impls: [(
                                    "Tr".to_owned(),
                                    vec![method(
                                        "id",
                                        vec![("p".into(), t())],
                                        t(),
                                        vec![ret(Expr::local("p", t()))],
                                    )],
                                )]
                                .into_iter()
                                .collect(),
                                ..class("D", vec![("a", Ty::Int("u64"))], Vec::new()).1
                            },
                        ),
                        class("R", vec![("a", Ty::Float), ("b", t())], Vec::new()),
                    ]
                    .into_iter()
                    .collect(),
                    enums: [
                        en(
                            "E",
                            vec![
                                Variant::Unit("A".into()),
                                Variant::Tuple("B".into(), Ty::Int("u64")),
                            ],
                            Vec::new(),
                        ),
                        en("I", vec![Variant::Unit("A".into())], Vec::new()),
                        en(
                            "K",
                            vec![
                                Variant::Unit("Ku".into()),
                                Variant::Tuple("Kt".into(), Ty::Int("u64")),
                            ],
                            Vec::new(),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                    wire: [
                        ("D".to_owned(), wire(Tagging::External, &[("a", "x")])),
                        ("E".to_owned(), wire(Tagging::External, &[("B", "b")])),
                        ("I".to_owned(), wire(Tagging::Internal("t".into()), &[])),
                    ]
                    .into_iter()
                    .collect(),
                    conversions: vec![conversion(
                        "K",
                        Ty::Int("u64"),
                        Expr::local("v", Ty::Int("u64")),
                    )],
                    functions: vec![into_k],
                    dicts: [("Tr".to_owned(), "D".to_owned())].into_iter().collect(),
                    traits: [(
                        "Tr".to_owned(),
                        vec![Func::new(
                            "f",
                            vec![("p".into(), t())],
                            Ty::Int("u64"),
                            Vec::new(),
                        )],
                    )]
                    .into_iter()
                    .collect(),
                    ..Module::default()
                };
                let config = PhpConfig {
                    header: "// header".into(),
                    namespace: String::new(),
                    types_require: "types".into(),
                };

                let php = Emitter::new(&m, &config).module();

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nrequire_once __DIR__ . '/types.php';\n\n/**\n * @param object|array<mixed> $value\n * @return array<array{string, mixed}>\n */\nfunction entries(object|array $value): array\n{\n    $entries = [];\n\n    foreach (is_object($value) ? get_object_vars($value) : $value as $k => $v) {\n        $entries[] = [(string) $k, $v];\n    }\n\n    return $entries;\n}\n\ninterface Tr {\n    public function f(mixed $p): int;\n}\n\nclass R {\n    public function __construct(public float $a, public mixed $b) {}\n}\n\nfinal class D_Tr {\n    public static function id(D $self, mixed $p): mixed {\n        return $p;\n    }\n}\n\nfunction into_K(int|E $v): K {\n    if (is_int($v)) {\n        return K::Kt($v);\n    }\n    /** @var E $value */\n    $value = $v;\n    return 1;\n}\n\nclass Root {\n    public function rest(bool $b, int|E $into): void {\n        A::B;\n        $x->y;\n        $d->a;\n        new D(a: 1);\n        $d;\n        $d;\n        (int) 1;\n        (float) 1;\n        1;\n        1;\n        1;\n        '';\n        'a\\'b' . $x . 1;\n        D_make(1);\n        $l[] = 1;\n        $l[] = 2;\n        str_repeat($s, 2);\n        array_map(fn() => 1, $l);\n        E::B(1);\n        I::A();\n        array_map(fn($e) => [$e[0], $e[1]], entries($d));\n        function () {\n            $z = 1;\n        };\n        fn() => ($b ? 1 : 2);\n        function () use (&$b) {\n            if ($b) {\n                1;\n            }\n        };\n        if ($b) {\n            3;\n        } else {\n            4;\n        }\n        if ($o !== null) {\n            $y = $o;\n            return $y;\n        }\n        if ($o === null) {\n            return $y;\n        }\n    }\n\n    public function empty(): void {\n    }\n\n    public function param(mixed $p): mixed {\n        return $p;\n    }\n}\n\n"
                );
                assert_eq!(php.notes, Vec::<String>::new());
                assert_eq!(php.unsupported, Vec::<String>::new());
            }

            #[test]
            fn module_should_emit_a_simple_builder_without_panic_helper() {
                let php = emitted(
                    r#"
                    pub struct Root;
                    impl Root {
                        pub fn n(&self) -> u64 {
                            1
                        }
                    }
                    "#,
                    &[],
                    &[],
                );

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nclass Root {\n    public function n(): int {\n        return 1;\n    }\n}\n\n"
                );
            }

            #[test]
            fn module_should_unwrap_the_options_of_the_lists_without_their_fallback() {
                let php = emitted(
                    r#"
                    pub struct Root { pub l: Vec<u64>, pub o: Option<u64> }
                    impl Root {
                        pub fn f(&mut self, n: u64) -> u64 {
                            if self.l.len() > 1 {
                                let a = self.l.pop().unwrap_or_default();
                                let b = self.l.pop().unwrap_or_default();
                                return a + b;
                            }
                            if self.l.len() > 0 {
                                return self.l.pop().map(|x| x + 1).expect("e");
                            }
                            if self.l.len() > n {
                                return self.l.pop().expect("e");
                            }
                            if n > 1 {
                                return *self.l.last_mut().unwrap();
                            }
                            let c = self.l.iter().find(|x| **x > 1).expect("e");
                            let d = self.l.iter().find(|x| **x > 2).map(|x| x + 1);
                            let e = self.o.unwrap();
                            c + d.expect("e") + e
                        }
                    }
                    "#,
                    &[],
                    &[],
                );

                assert_eq!(php.unsupported, Vec::<String>::new());
                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nclass Root {\n    /**\n     * @param array<int> $l\n     */\n    public function __construct(public array $l, public int|null $o) {}\n\n    public function f(int $n): int {\n        if (count($this->l) > 1) {\n            $a = array_pop($this->l);\n            $b = (array_pop($this->l) ?? 0);\n            return $a + $b;\n        }\n        if (count($this->l) > 0) {\n            return ((fn($x) => $x + 1)(array_pop($this->l)) ?? throw new \\RuntimeException('e'));\n        }\n        if (count($this->l) > $n) {\n            return (array_pop($this->l) ?? throw new \\RuntimeException('e'));\n        }\n        if ($n > 1) {\n            return ($this->l[count($this->l) - 1] ?? throw new \\RuntimeException('called `Option::unwrap()` on a `None` value'));\n        }\n        $c = (array_values(array_filter($this->l, fn($x) => $x > 1))[0] ?? throw new \\RuntimeException('e'));\n        $d = (fn($some) => $some === null ? null : (fn($x) => $x + 1)($some))((array_values(array_filter($this->l, fn($x) => $x > 2))[0] ?? null));\n        $e = ($this->o ?? throw new \\RuntimeException('called `Option::unwrap()` on a `None` value'));\n        return ($c + ($d ?? throw new \\RuntimeException('e'))) + $e;\n    }\n}\n\n"
                );
            }

            #[test]
            fn module_should_emit_the_normalizer_tests_the_accepted_types_do_not_imply() {
                let php = emitted(
                    r#"
                    pub struct Root;
                    pub struct V { pub n: u8 }
                    pub struct A { pub v: V }
                    pub struct Vs(pub Vec<V>);
                    impl From<u8> for V {
                        fn from(n: u8) -> Self { V { n } }
                    }
                    impl<T: Into<V>> From<(T, T)> for A {
                        fn from(v: (T, T)) -> Self { A { v: v.0.into() } }
                    }
                    impl From<Vec<u8>> for A {
                        fn from(v: Vec<u8>) -> Self { A { v: V { n: 1 } } }
                    }
                    impl From<(String, u8, u8)> for A {
                        fn from(v: (String, u8, u8)) -> Self { A { v: V { n: v.1 } } }
                    }
                    impl From<u64> for Vs {
                        fn from(v: u64) -> Self { Vs(vec![V { n: 1 }]) }
                    }
                    impl From<Vec<V>> for Vs {
                        fn from(v: Vec<V>) -> Self { Vs(v) }
                    }
                    impl Root {
                        pub fn a<T: Into<A>>(&self, v: T) -> A { v.into() }
                        pub fn vs<T: Into<Vs>>(&self, v: T) -> Vs { v.into() }
                    }
                    "#,
                    &[],
                    &[],
                );

                assert_eq!(php.unsupported, Vec::<String>::new());
                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\n/**\n * @param array<mixed> $values\n * @param callable(mixed): bool $test\n */\nfunction every(array $values, callable $test): bool\n{\n    foreach ($values as $value) {\n        if (!$test($value)) {\n            return false;\n        }\n    }\n\n    return true;\n}\n\n/**\n * @param A|array{V|int, V|int}|array<int>|array{string, int, int} $v\n */\nfunction into_A(A|array $v): A {\n    if (is_array($v) && array_is_list($v) && count($v) === 2) {\n        /** @var array{V|int, V|int} $value */\n        $value = $v;\n        return new A(v: into_V($value[0]));\n    }\n    if (is_array($v) && array_is_list($v) && count($v) === 3 && is_string($v[0])) {\n        /** @var array{string, int, int} $value */\n        $value = $v;\n        return new A(v: new V(n: $value[1]));\n    }\n    if (is_array($v) && array_is_list($v) && every($v, fn(mixed $x): bool => is_int($x))) {\n        /** @var array<int> $value */\n        $value = $v;\n        return new A(v: new V(n: 1));\n    }\n    /** @var A $value */\n    $value = $v;\n    return $value;\n}\n\n/**\n * @phpstan-assert-if-true V|int $v\n */\nfunction is_into_V(mixed $v): bool {\n    return (is_int($v)) || ($v instanceof V);\n}\n\nfunction into_V(V|int $v): V {\n    if (is_int($v)) {\n        return new V(n: $v);\n    }\n    /** @var V $value */\n    $value = $v;\n    return $value;\n}\n\n/**\n * @param array<V>|int|array<V|int> $v\n * @return array<V>\n */\nfunction into_Vs(array|int $v): array {\n    if (is_int($v)) {\n        return [new V(n: 1)];\n    }\n    if (array_is_list($v) && every($v, fn(mixed $x): bool => $x instanceof V)) {\n        /** @var array<V> $value */\n        $value = $v;\n        return $value;\n    }\n    /** @var array<V|int> $value */\n    $value = $v;\n    return array_map(fn($x0) => into_V($x0), $value);\n}\n\nclass Root {\n    /**\n     * @param A|array{V|int, V|int}|array<int>|array{string, int, int} $v\n     */\n    public function a(A|array $v): A {\n        return into_A($v);\n    }\n\n    /**\n     * @param array<V>|int|array<V|int> $v\n     * @return array<V>\n     */\n    public function vs(array|int $v): array {\n        return into_Vs($v);\n    }\n}\n\n"
                );
            }

            #[test]
            fn module_should_emit_the_serialized_names_of_the_wire_types() {
                let php = emitted(
                    r#"
                    pub struct Root;
                    #[derive(Serialize)]
                    #[serde(rename_all = "lowercase")]
                    pub enum W { Ab(Q), Cd }
                    #[derive(Serialize)]
                    pub struct Q { #[serde(rename = "x")] pub a: u8 }
                    "#,
                    &[],
                    &["W"],
                );

                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nclass Root {\n}\n\n"
                );
            }
        }
    }
}
