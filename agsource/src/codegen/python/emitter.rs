//! The Python emitter: lowers the IR into Python 3.11+ code. The builders
//! are classes with method chaining, the serde types the dataclasses of
//! [`Emitter::types`] and the conversions normalizer functions over the
//! union of the types they accept. The generics are erased, a closure of
//! more than an expression is a nested `def` before its statement and the
//! `Option` and list methods without a Python expression are the helpers of
//! the [runtime](PythonConfig::runtime) module.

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

/// The keywords of Python, a name that is one gets a trailing `_`.
const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

/// The builtins, imports and helpers the emitted code calls: a local that
/// is one gets a trailing `_`.
const RESERVED: &[&str] = &[
    "Any",
    "Callable",
    "SimpleNamespace",
    "TypeGuard",
    "abc",
    "all",
    "any",
    "bool",
    "cast",
    "dataclasses",
    "entries",
    "enum",
    "expect",
    "find",
    "float",
    "int",
    "is_record",
    "isinstance",
    "json_array",
    "json_at",
    "json_bool",
    "json_float",
    "json_int",
    "json_list",
    "json_object",
    "json_option",
    "json_str",
    "json_value",
    "json_variant",
    "last",
    "len",
    "list",
    "map",
    "map_some",
    "object",
    "panic",
    "pop",
    "pytest",
    "str",
    "super",
    "tuple",
    "type",
    "unwrap",
    "unwrap_err",
    "unwrap_or",
];

/// Configuration for the Python emitter.
#[derive(Clone, Debug, Default)]
pub struct PythonConfig {
    /// The comment the file starts with.
    pub header: String,
    /// The module of the helpers the code calls, e.g. `._runtime`.
    pub runtime: String,
    /// The modules whose names the code uses, star imported.
    pub imports: Vec<String>,
}

/// An emitted Python module.
#[derive(Debug)]
pub struct Python {
    pub code: String,
    /// What Python represents differently from Rust.
    pub notes: Vec<String>,
    /// The expressions without a Python form, `function: expression`,
    /// emitted as `unsupported()`.
    pub unsupported: Vec<String>,
    /// The names the module declares, in the order of its `__all__`.
    pub exported: Vec<String>,
    /// The helpers the module imports from the [runtime](fn@super::runtime).
    pub helpers: Vec<&'static str>,
}

/// The names in the order of `__all__` of ruff: the constants, the classes
/// and then the functions.
pub fn sorted_names(names: &[String]) -> Vec<String> {
    let mut names = names.to_vec();
    names.sort_by_key(|n| (name_rank(n), n.clone()));
    names.dedup();
    names
}

/// The names in the order of an import of ruff: [`sorted_names`] ignoring
/// the case.
pub fn sorted_imports(names: &[String]) -> Vec<String> {
    let mut names = names.to_vec();
    names.sort_by_key(|n| (name_rank(n), n.to_lowercase(), n.clone()));
    names.dedup();
    names
}

/// The kind of the name as ruff infers it: a constant of more than a
/// character with no lowercase, a class starting uppercase, or another.
fn name_rank(name: &str) -> usize {
    if name.chars().nth(1).is_some()
        && name.chars().any(char::is_uppercase)
        && !name.chars().any(char::is_lowercase)
    {
        0
    } else if name.starts_with(char::is_uppercase) {
        1
    } else {
        2
    }
}

/// The `__all__` of the names.
pub fn dunder_all(names: &[String]) -> String {
    let names: Vec<String> = names.iter().map(|n| py_string(n)).collect();
    format!("__all__ = [{}]\n", names.join(", "))
}

/// The Python emitter of a lowered module.
pub struct Emitter<'a> {
    m: &'a Module,
    config: &'a PythonConfig,
    out: String,
    notes: Vec<String>,
    unsupported: Vec<String>,
    /// The function being emitted, for [`Python::unsupported`].
    current: String,
    /// The class being emitted, the type of `self`.
    class: String,
    /// The name of the receiver, `self` or `self_` of the static methods
    /// of a dictionary.
    this: &'static str,
    /// The conversion targets with an `is_into_*` guard.
    guarded: BTreeSet<String>,
    /// The conversion targets with a `try_into_*` of a caller's value.
    checked: BTreeSet<String>,
    /// The generics of the current function and its class.
    generics: Vec<Generic>,
    /// The indent of the current statement, for the closures it hoists.
    indent: usize,
    /// The traits are types bounding the generics, as in a
    /// [client](Emitter::client), not the callers' objects.
    pub(crate) bounded: bool,
    /// The helpers of the runtime module the code calls.
    helpers: BTreeSet<&'static str>,
    /// The import statements of the standard library the code needs.
    imports: BTreeSet<&'static str>,
    /// The types of the arms of the normalizers, by target.
    accepted: BTreeMap<String, Vec<Ty>>,
    /// The types another module declares, such as the types file.
    external: BTreeSet<String>,
    /// The normalizers whose accepted types are being expanded.
    expanding: RefCell<Vec<String>>,
    /// The closures of the current statement as nested functions, written
    /// before its next line.
    hoisted: Vec<String>,
    /// The number of hoisted closures, for their names.
    closures: usize,
    /// The names the module declares, its `__all__`.
    exported: Vec<String>,
}

impl<'a> Emitter<'a> {
    pub fn new(m: &'a Module, config: &'a PythonConfig) -> Self {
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
            notes: Vec::new(),
            unsupported: Vec::new(),
            current: String::new(),
            class: String::new(),
            this: "self",
            guarded: BTreeSet::new(),
            checked: BTreeSet::new(),
            generics: Vec::new(),
            indent: 0,
            bounded: false,
            helpers: BTreeSet::new(),
            imports: BTreeSet::new(),
            accepted,
            external: BTreeSet::new(),
            expanding: RefCell::new(Vec::new()),
            hoisted: Vec::new(),
            closures: 0,
            exported: Vec::new(),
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

    /// The query builder module: the abstract classes of the traits, the
    /// records, the dictionaries, the normalizers, the methods of the data
    /// types and the builders.
    pub fn module(mut self) -> Python {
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

        self.finish(true)
    }

    /// The tests as the pytest functions `test_<name>`, importing the
    /// `modules`, after the dictionaries of the
    /// [test types](Module::test_types).
    pub fn tests(mut self) -> Python {
        let m = self.m;
        self.test_dicts();

        for f in &m.tests {
            self.current = f.name.clone();
            let test = f.name.replace("::", "_");
            self.out.push_str("\n\n");

            match f.ignore.as_deref() {
                Some(reason) => {
                    self.imports.insert("import pytest");
                    let reason = if reason.is_empty() { "ignored" } else { reason };
                    self.line(
                        0,
                        &format!("@pytest.mark.skip(reason={})", py_string(reason)),
                    );
                    self.line(0, &format!("def test_{test}() -> None:"));
                    self.line(1, "pass");
                }
                None => {
                    self.line(0, &format!("def test_{test}() -> None:"));
                    self.block(&f.body, 1);
                }
            }
        }

        self.finish(false)
    }

    /// The module: the header, the imports, the code and its `__all__`.
    pub(crate) fn finish(self, exports: bool) -> Python {
        let mut head = format!(
            "{}\n\nfrom __future__ import annotations\n",
            self.config.header
        );
        let mut plain = Vec::new();
        let mut from: BTreeMap<&str, Vec<&str>> = BTreeMap::new();

        for i in &self.imports {
            match i
                .strip_prefix("from ")
                .and_then(|i| i.split_once(" import "))
            {
                Some((module, name)) => from.entry(module).or_default().push(name),
                None => plain.push(*i),
            }
        }

        if !self.imports.is_empty() {
            head.push('\n');
        }

        for i in plain {
            let _ = writeln!(head, "{i}");
        }

        for (module, names) in from {
            let _ = writeln!(head, "from {module} import {}", names.join(", "));
        }

        let mut local: Vec<(&str, String)> = self
            .config
            .imports
            .iter()
            .map(|module| (module.as_str(), "*".to_owned()))
            .collect();

        if !self.helpers.is_empty() {
            let helpers: Vec<&str> = self.helpers.iter().copied().collect();
            local.push((&self.config.runtime, helpers.join(", ")));
        }

        local.sort();

        if !local.is_empty() {
            head.push('\n');
        }

        for (module, names) in local {
            let _ = writeln!(head, "from {module} import {names}");
        }

        let mut code = head + &self.out;

        let exported = if exports {
            sorted_names(&self.exported)
        } else {
            Vec::new()
        };

        if !exported.is_empty() {
            let _ = write!(code, "\n\n{}", dunder_all(&exported));
        }

        Python {
            code,
            notes: self.notes,
            unsupported: self.unsupported,
            exported,
            helpers: self.helpers.into_iter().collect(),
        }
    }

    // ── Types ────────────────────────────────────────────────────────────

    /// The type annotation: the generics are erased.
    pub(crate) fn ty(&self, ty: &Ty) -> String {
        match ty {
            Ty::Unit => "None".into(),
            Ty::Bool => "bool".into(),
            Ty::Int(_) => "int".into(),
            Ty::Float => "float".into(),
            Ty::Str => "str".into(),
            Ty::List(inner) => format!("list[{}]", self.ty(inner)),
            Ty::Tuple(items) if items.is_empty() => "tuple[()]".into(),
            Ty::Tuple(items) => {
                let items: Vec<String> = items.iter().map(|t| self.ty(t)).collect();
                format!("tuple[{}]", items.join(", "))
            }
            Ty::Option(inner) => union(vec![self.ty(inner), "None".into()]),
            Ty::Named(name, _) => match self.alias(name) {
                Some(alias) => self.ty(&alias),
                None if self.is_declared(name) => name.clone(),
                None => "Any".into(),
            },
            Ty::Param(p) if self.is_reflective(p) => "object".into(),
            Ty::Param(p) => self.bound(p).unwrap_or_else(|| "Any".into()),
            Ty::Into(to) => self.expanded(to),
            Ty::Dict(tr, _) => tr.clone(),
            Ty::Ref(inner) => self.ty(inner),
            Ty::Fn => "Callable[..., Any]".into(),
            Ty::SelfTy | Ty::Result(..) | Ty::Unknown => "Any".into(),
        }
    }

    /// [`Emitter::ty`] noting the imports of `typing` it names.
    pub(crate) fn annotation(&mut self, ty: &Ty) -> String {
        let ty = self.ty(ty);

        if ty.contains("Any") {
            self.imports.insert("from typing import Any");
        }

        if ty.contains("Callable") {
            self.imports.insert("from collections.abc import Callable");
        }

        if ty.contains("Sequence") {
            self.imports.insert("from collections.abc import Sequence");
        }

        ty
    }

    fn accepted(&self, to: &str) -> &[Ty] {
        self.accepted.get(to).map_or(&[], Vec::as_slice)
    }

    /// The union of the types the normalizer accepts, `Any` where the
    /// normalizers accept each other.
    fn expanded(&self, to: &str) -> String {
        if self.expanding.borrow().iter().any(|t| t == to) {
            return "Any".into();
        }

        self.expanding.borrow_mut().push(to.to_owned());
        let types: Vec<String> = self.accepted(to).iter().map(|t| self.input_ty(t)).collect();
        self.expanding.borrow_mut().pop();
        union(types)
    }

    /// The type of a value a normalizer accepts: a list is a `Sequence`, a
    /// `list` of a narrower type is not a `list` of the union.
    fn input_ty(&self, ty: &Ty) -> String {
        match ty {
            Ty::List(inner) => format!("Sequence[{}]", self.input_ty(inner)),
            Ty::Option(inner) => union(vec![self.input_ty(inner), "None".into()]),
            Ty::Tuple(items) if !items.is_empty() => {
                let items: Vec<String> = items.iter().map(|t| self.input_ty(t)).collect();
                format!("tuple[{}]", items.join(", "))
            }
            Ty::Ref(inner) => self.input_ty(inner),
            ty => self.ty(ty),
        }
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

    /// Whether Python has the type: a class or an enum.
    fn is_declared(&self, name: &str) -> bool {
        self.m.classes.contains_key(name)
            || self.m.enums.contains_key(name)
            || self.m.opaque.contains_key(name)
            || self.m.traits.contains_key(name)
            || self.external.contains(name)
    }

    /// Whether the enum is an `enum.Enum`: externally tagged unit variants
    /// are the strings of their names.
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
    /// the objects or dicts of the caller.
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

    /// The trait, or for a marker trait its supertrait, with a Python type.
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

    /// Whether the value is an object with the fields as attributes.
    fn has_properties(&self, e: &Expr) -> bool {
        matches!(e.k, K::This)
            || e.ty.name().is_some_and(|n| {
                self.is_class(n) || (self.m.classes.contains_key(n) && self.alias(n).is_none())
            })
    }

    /// The signatures of the abstract class of a trait.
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
            Lit::Bool(true) => "True".into(),
            Lit::Bool(false) => "False".into(),
            Lit::Int(i) => i.to_string(),
            Lit::Float(f) => format!("{f:?}"),
            Lit::Str(s) => py_string(s),
            Lit::Unit => "None".into(),
        }
    }

    /// The expressions separated by commas, a conditional without its
    /// parentheses.
    fn list(&mut self, items: &[Expr]) -> String {
        items
            .iter()
            .map(|e| self.arg(e))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The argument of a call: a conditional without its parentheses.
    fn arg(&mut self, e: &Expr) -> String {
        let item = self.expr(e);

        match &e.k {
            K::If { .. } if item.starts_with('(') && item.ends_with(')') => {
                item[1..item.len() - 1].to_owned()
            }
            _ => item,
        }
    }

    fn helper(&mut self, name: &'static str) -> &'static str {
        self.helpers.insert(name);
        name
    }

    // ── Expressions ──────────────────────────────────────────────────────

    pub(crate) fn expr(&mut self, e: &Expr) -> String {
        match &e.k {
            K::This => self.this.into(),
            K::Local(name) => py_local(name),
            K::Lit(lit) => Self::lit(lit),
            K::Array(items) => format!("[{}]", self.list(items)),
            K::Tuple(items) if items.len() == 1 => format!("({},)", self.list(items)),
            K::Tuple(items) => format!("({})", self.list(items)),
            K::Construct { class, fields } if self.is_class(class) => {
                let args: Vec<String> = self.m.classes[class]
                    .fields
                    .iter()
                    .map(|(name, _)| {
                        fields
                            .iter()
                            .find(|(f, _)| f == name)
                            .map_or("None".into(), |(_, value)| self.expr(value))
                    })
                    .collect();
                format!("{class}({})", args.join(", "))
            }
            K::Construct { class, fields } if self.m.test_types.contains(class) => {
                self.imports.insert("from types import SimpleNamespace");
                let fields: Vec<String> = fields
                    .iter()
                    .map(|(name, value)| format!("{}={}", py_member(name), self.arg(value)))
                    .collect();
                format!("SimpleNamespace({})", fields.join(", "))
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
                    .map(|(name, value)| format!("{}={}", py_member(name), self.arg(value)))
                    .collect();
                format!("{class}({})", fields.join(", "))
            }
            K::Variant { en, payload, .. } if en == "Option" => match payload {
                Some(p) => self.expr(p),
                None => "None".into(),
            },
            K::Variant { en, var, payload } => self.variant(en, var, payload.as_deref()),
            K::Path(path) => path.join("."),
            K::Field { base, name }
                if name.parse::<usize>().is_ok() && !self.has_properties(base) =>
            {
                format!("{}[{name}]", self.receiver(base))
            }
            K::Field { base, name } => {
                let class = match &base.k {
                    K::This => Some(self.class.clone()),
                    _ => base.ty.name().map(str::to_owned),
                };
                let attribute = self.attribute(class.as_deref(), name);
                format!("{}.{attribute}", self.receiver(base))
            }
            K::Payload { base, en, var } => match self.m.variant(en, var) {
                Some(Variant::Struct(..)) => self.expr(base),
                _ => format!("{}.value", self.receiver(base)),
            },
            K::Unwrap(value) | K::Ref(value) | K::Deref(value) | K::Await(value) => {
                self.expr(value)
            }
            K::Index { base, index } => {
                format!("{}[{}]", self.receiver(base), self.expr(index))
            }
            K::Call {
                callee: Callee::Intrinsic(Intrinsic::UnwrapErr),
                recv,
                ..
            } => {
                let unwrap_err = self.helper("unwrap_err");
                let inner = recv.as_deref().map(|r| self.expr(r)).unwrap_or_default();
                let error = match &e.ty {
                    Ty::Named(name, _) => name.as_str(),
                    _ => "BaseException",
                };
                format!("{unwrap_err}(lambda: {inner}, {error})")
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
                format!("{}({})", normalizer(to), self.arg(value))
            }
            K::Fields(value) => self.fields(value, &e.ty),
            K::Binary { op: "||", l, r } if let Some(starts) = self.starts_with_any(l, r) => starts,
            K::Binary { op, l, r } => {
                let op = match *op {
                    "&&" => "and",
                    "||" => "or",
                    "/" if matches!(l.ty, Ty::Int(_)) && matches!(r.ty, Ty::Int(_)) => "//",
                    op => op,
                };
                format!("{} {op} {}", self.operand(l), self.operand(r))
            }
            K::Not(value) => self.not(value),
            K::If {
                cond,
                then,
                els: Some(els),
            } if then.len() == 1 && els.len() == 1 => format!(
                "({} if {} else {})",
                self.expr(returned(&then[0])),
                self.expr(cond),
                self.expr(returned(&els[0]))
            ),
            K::Closure { params, body } => self.closure(params, body),
            K::Format(pieces) => self.concat(pieces),
            K::Cast(value) => match &e.ty {
                Ty::Int(_) => format!("int({})", self.expr(value)),
                Ty::Float => format!("float({})", self.expr(value)),
                _ => self.expr(value),
            },
            K::Panic(message) => format!("{}({})", self.helper("panic"), py_string(message)),
            _ => self.unsupported(&print::expr(e)),
        }
    }

    /// The negation: of a comparison its inverse.
    fn not(&mut self, value: &Expr) -> String {
        match &value.k {
            K::Binary { op: "==", l, r } => {
                format!("{} != {}", self.operand(l), self.operand(r))
            }
            K::Binary { op: "!=", l, r } => {
                format!("{} == {}", self.operand(l), self.operand(r))
            }
            K::Call {
                callee: Callee::Intrinsic(Intrinsic::IsEmpty),
                recv: Some(r),
                ..
            } => format!("len({}) != 0", self.expr(r)),
            K::Call {
                callee: Callee::Intrinsic(Intrinsic::IsSome),
                recv: Some(r),
                ..
            } => format!("{} is None", self.receiver(r)),
            K::Call {
                callee: Callee::Intrinsic(Intrinsic::IsNone),
                recv: Some(r),
                ..
            } => format!("{} is not None", self.receiver(r)),
            _ => format!("not {}", self.operand(value)),
        }
    }

    /// The `startswith` of the prefixes of both operands of `||` with the
    /// same receiver.
    fn starts_with_any(&mut self, l: &Expr, r: &Expr) -> Option<String> {
        let prefix = |e: &'_ Expr| match &e.k {
            K::Call {
                callee: Callee::Intrinsic(Intrinsic::StartsWith),
                recv: Some(recv),
                args,
            } if args.len() == 1 => Some((print::expr(recv), recv.clone(), args[0].clone())),
            _ => None,
        };
        let ((left, recv, a), (right, _, b)) = (prefix(l)?, prefix(r)?);

        if left != right {
            return None;
        }

        let recv = self.receiver(&recv);
        let prefixes = self.list(&[a, b]);
        Some(format!("{recv}.startswith(({prefixes}))"))
    }

    /// The comprehension of the intrinsic of a closure of one parameter
    /// and an expression.
    fn comprehension(&mut self, i: &Intrinsic, recv: &Expr, args: &[Expr]) -> Option<String> {
        let [
            Expr {
                k: K::Closure { params, body },
                ..
            },
        ] = args
        else {
            return None;
        };
        let ([param], [one]) = (params.as_slice(), body.as_slice()) else {
            return None;
        };

        if is_block_statement(one) {
            return None;
        }

        let values = self.expr(recv);
        let value = self.expr(returned(one));
        let param = py_local(param);

        Some(match i {
            Intrinsic::Map | Intrinsic::IterForEach if value == param => format!("list({values})"),
            Intrinsic::Any => format!("any({value} for {param} in {values})"),
            Intrinsic::All => format!("all({value} for {param} in {values})"),
            _ => format!("[{value} for {param} in {values}]"),
        })
    }

    /// The expression as the receiver of a call or an attribute: a lambda,
    /// a conditional or an operator in parentheses.
    fn receiver(&mut self, e: &Expr) -> String {
        let s = self.expr(e);

        if s.starts_with("lambda") || matches!(e.k, K::Binary { .. } | K::Not(_)) {
            return format!("({s})");
        }

        s
    }

    /// The operand of an operator: a nested operator in parentheses.
    fn operand(&mut self, e: &Expr) -> String {
        let s = self.expr(e);

        if s.starts_with("lambda")
            || matches!(
                e.k,
                K::Binary { .. }
                    | K::Not(_)
                    | K::Call {
                        callee: Callee::Intrinsic(Intrinsic::IsEmpty),
                        ..
                    }
            )
        {
            return format!("({s})");
        }

        s
    }

    /// A variant: the member of an `enum.Enum` or the factory of its class.
    fn variant(&mut self, en: &str, var: &str, payload: Option<&Expr>) -> String {
        let name = py_name(var);

        if self.is_backed(en) {
            return format!("{en}.{name}");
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
                    .map(|(f, value)| format!("{}={}", py_member(f), self.arg(value)))
                    .collect();
                format!("{en}.{name}({})", fields.join(", "))
            }
            (_, Some(p)) => format!("{en}.{name}({})", self.arg(p)),
            (_, None) => format!("{en}.{name}()"),
        }
    }

    /// A lambda of an expression, otherwise a nested function hoisted
    /// before the statement.
    fn closure(&mut self, params: &[String], body: &[Expr]) -> String {
        let declared: Vec<String> = params.iter().map(|p| py_local(p)).collect();

        if let [one] = body
            && !is_block_statement(one)
        {
            let value = self.expr(returned(one));

            return match declared.as_slice() {
                [] => format!("lambda: {value}"),
                _ => format!("lambda {}: {value}", declared.join(", ")),
            };
        }

        let name = format!("_closure{}", self.closures);
        self.closures += 1;
        let saved = std::mem::take(&mut self.out);
        let pending = std::mem::take(&mut self.hoisted);
        let indent = self.indent;
        let typed: Vec<String> = params
            .iter()
            .zip(&declared)
            .map(|(p, declared)| {
                let ty = local_ty(body, p).filter(is_concrete).unwrap_or(Ty::Unknown);
                format!("{declared}: {}", self.annotation(&ty))
            })
            .collect();
        let ret = match body.last().map(returned) {
            Some(tail) if !is_block_statement(tail) && is_concrete(&tail.ty) => tail.ty.clone(),
            _ => Ty::Unknown,
        };
        let ret = self.annotation(&ret);
        self.line(
            indent,
            &format!("def {name}({}) -> {ret}:", typed.join(", ")),
        );
        let assigned = assigned_captures(params, body);

        if !assigned.is_empty() {
            self.line(indent + 1, &format!("nonlocal {}", assigned.join(", ")));
        }

        self.block(body, indent + 1);
        let def = std::mem::replace(&mut self.out, saved);
        self.hoisted = pending;
        self.hoisted.push(def);
        name
    }

    /// String concatenation of the `format!` pieces.
    fn concat(&mut self, pieces: &[Expr]) -> String {
        let mut parts = Vec::new();
        self.concat_pieces(pieces, &mut parts);

        if parts.is_empty() {
            return "\"\"".into();
        }

        parts.join(" + ")
    }

    fn concat_pieces(&mut self, pieces: &[Expr], out: &mut Vec<String>) {
        for p in pieces {
            match &p.k {
                K::Lit(Lit::Str(s)) => {
                    if !s.is_empty() {
                        out.push(py_string(s));
                    }
                }
                K::Format(nested) => self.concat_pieces(nested, out),
                _ if matches!(p.ty, Ty::Bool) => {
                    let piece = self.expr(p);
                    out.push(format!("(\"true\" if {piece} else \"false\")"));
                }
                _ if matches!(p.ty.strip_ref(), Ty::Str) => {
                    let piece = self.operand(p);
                    out.push(piece);
                }
                _ => {
                    let piece = self.expr(p);
                    out.push(format!("str({piece})"));
                }
            }
        }
    }

    fn call(&mut self, callee: &Callee, recv: Option<&Expr>, args: &[Expr]) -> String {
        if let (
            Callee::Intrinsic(
                i @ (Intrinsic::Any | Intrinsic::All | Intrinsic::Map | Intrinsic::IterForEach),
            ),
            Some(recv),
        ) = (callee, recv)
            && let Some(comprehension) = self.comprehension(i, recv, args)
        {
            return comprehension;
        }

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
            return format!("{dict}.{}({a})", py_name(name));
        }

        let r = recv.map(|r| self.receiver(r)).unwrap_or_default();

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
                format!("{r}.{}({a})", py_name(name))
            }
            Callee::Static { class, name } if !self.is_class(class) => {
                format!("{class}_{name}({a})")
            }
            Callee::Static { class, name } => format!("{class}.{}({a})", py_name(name)),
            Callee::Extern(name) => format!("{name}({a})"),
            Callee::Intrinsic(i) => self.intrinsic(i, &r, &a, args),
            Callee::Path(..) | Callee::Method(..) => self.unsupported(&format!("{callee:?}")),
        }
    }

    /// The intrinsic of the receiver `r` with the arguments `a`.
    fn intrinsic(&mut self, i: &Intrinsic, r: &str, a: &str, args: &[Expr]) -> String {
        match i {
            Intrinsic::Push => format!("{r}.append({a})"),
            Intrinsic::Pop => format!("{}({r})", self.helper("pop")),
            Intrinsic::LastMut => format!("{}({r})", self.helper("last")),
            Intrinsic::Len => format!("len({r})"),
            Intrinsic::IsEmpty => format!("len({r}) == 0"),
            Intrinsic::Extend => format!("{r}.extend({a})"),
            Intrinsic::Reserve => "None".into(),
            Intrinsic::UnwrapOrDefault => format!("{}({r}, {a})", self.helper("unwrap_or")),
            Intrinsic::Expect => format!("{}({r}, {a})", self.helper("expect")),
            Intrinsic::Unwrap => format!("{}({r})", self.helper("unwrap")),
            Intrinsic::IsSome => format!("({r} is not None)"),
            Intrinsic::IsNone => format!("({r} is None)"),
            Intrinsic::MapSome => format!("{}({r}, {a})", self.helper("map_some")),
            Intrinsic::Find => format!("{}({r}, {a})", self.helper("find")),
            Intrinsic::Any => format!("any(map({a}, {r}))"),
            Intrinsic::All => format!("all(map({a}, {r}))"),
            Intrinsic::SortByKey => format!("{r}.sort(key={a})"),
            Intrinsic::Remove => format!("{r}.pop({a})"),
            Intrinsic::Repeat => format!("{r} * {}", self.operand(&args[0])),
            Intrinsic::PercentEncode => {
                self.imports.insert("import urllib.parse");
                format!("urllib.parse.quote({a}, safe=\"\")")
            }
            Intrinsic::Assert => format!("assert {a}"),
            Intrinsic::Map | Intrinsic::IterForEach => format!("list(map({a}, {r}))"),
            Intrinsic::MapOk => format!("{}({r})", paren_lambda(a)),
            Intrinsic::StartsWith => format!("{r}.startswith({a})"),
            Intrinsic::ToAsciiLowercase => format!("{r}.lower()"),
            Intrinsic::TrimEndMatches if args.first().and_then(Expr::single_char).is_some() => {
                format!("{r}.rstrip({a})")
            }
            Intrinsic::TrimEndMatches => self
                .unsupported("trim_end_matches of other than a printable ASCII character literal"),
            Intrinsic::AssertEq => self.assert_eq(args, "=="),
            Intrinsic::AssertNe => self.assert_eq(args, "!="),
            Intrinsic::MemTake | Intrinsic::MemSwap | Intrinsic::UnwrapErr => {
                self.unsupported(&format!("{i:?}"))
            }
        }
    }

    fn assert_eq(&mut self, args: &[Expr], op: &str) -> String {
        let left = self.operand(&args[0]);
        let right = self.operand(&args[1]);
        format!("assert {left} {op} {right}")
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
            Test::IsSome(base) => format!("{} is not None", self.expr(base)),
            Test::IsNone(base) => format!("{} is None", self.expr(base)),
            Test::IsVariant(base, en, var) if self.is_backed(en) => {
                format!("{} == {en}.{}", self.expr(base), py_name(var))
            }
            Test::IsVariant(base, en, var) => {
                format!("isinstance({}, {en}_{var})", self.expr(base))
            }
            Test::Eq(base, lit) => format!("{} == {}", self.expr(base), Self::lit(lit)),
        }
    }

    fn conditions(&mut self, tests: &[Test]) -> String {
        if tests.is_empty() {
            return "True".into();
        }

        tests
            .iter()
            .map(|t| self.test(t))
            .collect::<Vec<_>>()
            .join(" and ")
    }

    // ── Statements ───────────────────────────────────────────────────────

    /// The line, after the closures its statement hoists.
    pub(crate) fn line(&mut self, indent: usize, line: &str) {
        for def in std::mem::take(&mut self.hoisted) {
            self.out.push_str(&def);
        }

        let _ = writeln!(self.out, "{}{line}", "    ".repeat(indent));
    }

    /// The statements, `pass` when none is written.
    pub(crate) fn block(&mut self, body: &[Expr], indent: usize) {
        let start = self.out.len();

        for s in body {
            self.stmt(s, indent);
        }

        if self.out.len() == start {
            self.line(indent, "pass");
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
                let name = py_local(name);
                let annotation = value
                    .as_deref()
                    .filter(|v| needs_annotation(v))
                    .map(|v| self.annotation(&v.ty))
                    .filter(|ty| ty != "Any")
                    .map(|ty| format!(": {ty}"))
                    .unwrap_or_default();
                let value = value.as_deref().map_or("None".into(), |v| self.expr(v));
                self.line(indent, &format!("{name}{annotation} = {value}"));
            }
            K::Assign { place, value } => {
                let (place, value) = (self.expr(place), self.expr(value));
                self.line(indent, &format!("{place} = {value}"));
            }
            K::Return(value) => {
                let value = value
                    .as_ref()
                    .map(|v| format!(" {}", self.expr(v)))
                    .unwrap_or_default();
                self.line(indent, &format!("return{value}"));
            }
            K::If { cond, then, els } => {
                let cond = self.expr(cond);

                if cond == "True" && els.is_none() {
                    return self.block(then, indent);
                }

                self.line(indent, &format!("if {cond}:"));
                self.block(then, indent + 1);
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
                self.line(indent, &format!("if {cond}:"));
                self.arm(&binds, then, indent + 1);
                self.els(els.as_deref(), indent);
            }
            K::Match { value, arms } => self.arms(value, arms, indent),
            K::Throw(value) => {
                let value = self.expr(value);
                self.line(indent, &format!("raise {value}"));
            }
            K::Panic(message) => {
                self.line(
                    indent,
                    &format!("raise RuntimeError({})", py_string(message)),
                );
            }
            K::While { cond, body } => {
                let cond = self.expr(cond);
                self.line(indent, &format!("while {cond}:"));
                self.block(body, indent + 1);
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
                self.line(indent, &format!("for {} in {values}:", py_local(param)));
                self.block(body, indent + 1);
            }
            _ => {
                let e = self.expr(s);

                if e != "None" {
                    self.line(indent, &e);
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
                self.line(indent, &format!("{} = {place}", py_local(name)));
            }
        }

        self.block(body, indent);
    }

    fn arms(&mut self, value: &Expr, arms: &[(Pat, Vec<Expr>)], indent: usize) {
        let mut open = false;

        for (i, (pat, body)) in arms.iter().enumerate() {
            let (tests, binds) = pat.projections(value);

            if tests.is_empty() || i + 1 == arms.len() {
                let indent = if open {
                    self.line(indent, "else:");
                    indent + 1
                } else {
                    indent
                };
                // WHY: the match is exhaustive, the assert narrows the
                // value to the variant of the payload the arm reads.
                let variants: Vec<Test> = tests
                    .into_iter()
                    .filter(|t| matches!(t, Test::IsVariant(_, en, _) if !self.is_backed(en)))
                    .collect();

                if !variants.is_empty() && binds_used(&binds, body) {
                    let cond = self.conditions(&variants);
                    self.line(indent, &format!("assert {cond}"));
                }

                self.arm(&binds, body, indent);
                return;
            }

            let cond = self.conditions(&tests);
            let keyword = if open { "elif" } else { "if" };
            self.line(indent, &format!("{keyword} {cond}:"));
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
                let reported = self.unsupported.len();
                self.block(els, indent);
                let nested = std::mem::replace(&mut self.out, saved);
                let prefix = "    ".repeat(indent);

                if let Some(rest) = nested.strip_prefix(&format!("{prefix}if ")) {
                    let _ = write!(self.out, "{prefix}elif {rest}");
                } else {
                    self.unsupported.truncate(reported);
                    self.line(indent, "else:");
                    self.block(els, indent + 1);
                }
            }
            Some(els) if !els.is_empty() => {
                self.line(indent, "else:");
                self.block(els, indent + 1);
            }
            _ => {}
        }
    }

    // ── Normalizers ──────────────────────────────────────────────────────

    /// The test that a value is of the runtime representation of `ty`.
    fn guard(&mut self, ty: &Ty, v: &str) -> String {
        match ty {
            Ty::Bool => format!("isinstance({v}, bool)"),
            Ty::Int(_) => format!("(isinstance({v}, int) and not isinstance({v}, bool))"),
            Ty::Float => format!("isinstance({v}, float)"),
            Ty::Str => format!("isinstance({v}, str)"),
            Ty::Unit => format!("{v} is None"),
            Ty::List(inner) => {
                let inner = self.guard(inner, "x");
                format!("(isinstance({v}, list) and all({inner} for x in {v}))")
            }
            Ty::Tuple(items) => {
                let mut guards = vec![
                    format!("isinstance({v}, tuple)"),
                    format!("len({v}) == {}", items.len()),
                ];

                for (i, t) in items.iter().enumerate() {
                    guards.push(self.guard(t, &format!("{v}[{i}]")));
                }

                format!("({})", guards.join(" and "))
            }
            Ty::Option(inner) => format!("({v} is None or {})", self.guard(inner, v)),
            Ty::Ref(inner) => self.guard(inner, v),
            Ty::Into(to) => format!("is_{}({v})", normalizer(to)),
            Ty::Param(_) => format!("{}({v})", self.helper("is_record")),
            Ty::Named(name, _) => match self.alias(name) {
                Some(alias) => self.guard(&alias, v),
                None => format!("isinstance({v}, {name})"),
            },
            _ => "True".into(),
        }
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
                self.guard(&ty, "v")
            };

            if guards.contains(&guard) {
                self.notes.push(format!(
                    "{to}: `{}` has the Python representation of an earlier arm, dropped",
                    print::ty(&ty)
                ));
                continue;
            }

            guards.push(guard.clone());
            kept.push((ty, variant, binds, guard, body));
        }

        let into = Ty::Into(to.clone());
        let accepted = self.annotation(&into);
        let ret = self.annotation(&f.ret);

        if self.guarded.contains(&to) {
            let guarded = if accepted == "Any" {
                "bool".to_owned()
            } else {
                self.imports.insert("from typing import TypeGuard");
                format!("TypeGuard[{accepted}]")
            };
            let name = format!("is_{}", f.name);
            self.exported.push(name.clone());
            self.out.push_str("\n\n");
            self.line(0, &format!("def {name}(v: object) -> {guarded}:"));
            let all = merged_guards(&guards);
            self.line(1, &format!("return {}", all.join(" or ")));
        }

        self.exported.push(f.name.clone());
        self.out.push_str("\n\n");
        self.line(0, &format!("def {}(v: {accepted}) -> {ret}:", f.name));
        let last = kept.len().saturating_sub(1);

        for (i, (ty, variant, binds, guard, mut body)) in kept.into_iter().enumerate() {
            body.rewrite(&mut |e| {
                if let K::Local(n) = &e.k
                    && let Some((_, place)) = binds.iter().find(|(b, _)| b == n)
                    && !matches!(&place.k, K::Local(x) if x == n)
                {
                    *e = place.clone();
                }
            });
            // WHY: mypy narrows `v` by the `isinstance` of a primitive or a
            // class only, the other arms cast it.
            let tail = i == last;
            let narrowed = variant
                || matches!(
                    ty,
                    Ty::Bool | Ty::Int(_) | Ty::Float | Ty::Str | Ty::Named(..)
                );
            let indent = if tail { 1 } else { 2 };

            if !tail {
                self.line(1, &format!("if {guard}:"));
            }

            if tail || !narrowed {
                // WHY: a name per arm, mypy types a name by its first
                // assignment.
                let value = fresh(std::slice::from_ref(&body), &format!("value{i}"));
                body.rewrite(&mut |e| {
                    if matches!(&e.k, K::Local(n) if n == "v") {
                        e.k = K::Local(value.clone());
                    }
                });
                self.imports.insert("from typing import cast");
                self.imports.insert("from typing import Any");
                let ty = self.annotation(&ty);
                self.line(indent, &format!("{value}: {ty} = cast(Any, v)"));
            }

            if is_statement(&body) {
                let mut block = vec![body];
                return_tail(&mut block);
                self.block(&block, indent);
            } else {
                let body = self.expr(&body);
                self.line(indent, &format!("return {body}"));
            }
        }

        if self.checked.contains(&to) {
            let name = format!("try_{}", f.name);
            self.exported.push(name.clone());
            self.out.push_str("\n\n");
            self.line(0, &format!("def {name}(v: object) -> {ret}:"));
            self.line(1, &format!("if is_{}(v):", f.name));
            self.line(2, &format!("return {}(v)", f.name));
            self.line(
                1,
                &format!("raise TypeError(\"no {to} of \" + type(v).__name__)"),
            );
        }
    }

    // ── Class / function emission ────────────────────────────────────────

    /// The parameters as `name: type`, after `self` for a method.
    fn params(&mut self, f: &Func, method: bool) -> String {
        let mut params: Vec<String> = Vec::new();

        if method {
            params.push("self".into());
        }

        for (n, t) in &f.params {
            let ty = self.annotation(t);
            params.push(format!("{}: {ty}", py_local(n)));
        }

        params.join(", ")
    }

    /// The `def` line of the function, `method` with `self`.
    fn signature(&mut self, f: &Func, method: bool) -> String {
        let params = self.params(f, method);
        let ret = self.annotation(&f.ret);
        format!("def {}({params}) -> {ret}:", py_name(&f.name))
    }

    /// The function at `indent`, a method with `self` or a static method of
    /// a class.
    fn func(&mut self, f: &Func, indent: usize, kind: Kind) {
        self.current = f.name.clone();
        self.generics = f.generics.clone();

        if kind == Kind::Static {
            self.line(indent, "@staticmethod");
        }

        let signature = self.signature(f, kind == Kind::Method);
        self.line(indent, &signature);
        self.block(&f.body, indent + 1);
    }

    /// The abstract class of a trait the callers implement.
    fn trait_interface(&mut self, name: &str) {
        self.imports.insert("import abc");
        self.exported.push(name.to_owned());
        self.out.push_str("\n\n");
        self.line(0, &format!("class {name}(abc.ABC):"));
        let sigs: Vec<&Func> = self.interface_sigs(name).collect();

        if sigs.is_empty() {
            self.line(1, "pass");
        }

        for (i, f) in sigs.into_iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }

            self.abstract_method(f);
        }
    }

    pub(crate) fn abstract_method(&mut self, f: &Func) {
        self.imports.insert("import abc");
        self.current = f.name.clone();
        self.generics = f.generics.clone();
        self.line(1, "@abc.abstractmethod");
        let signature = self.signature(f, true);
        self.line(1, &format!("{signature} ..."));
    }

    /// The `__init__` of the fields.
    fn constructor(&mut self, class: &str, fields: &[(String, Ty)], error: Option<&str>) {
        let mut params = vec!["self".to_owned()];

        for (n, t) in fields {
            let ty = self.annotation(t);
            params.push(format!("{}: {ty}", py_member(n)));
        }

        self.line(1, &format!("def __init__({}) -> None:", params.join(", ")));

        for (n, _) in fields {
            let attribute = self.attribute(Some(class), n);
            self.line(2, &format!("self.{attribute} = {}", py_member(n)));
        }

        if let Some(message) = error {
            self.line(2, &format!("super().__init__({message})"));
        }

        if fields.is_empty() && error.is_none() {
            self.line(2, "pass");
        }
    }

    fn record(&mut self, c: &Class) {
        self.current = c.name.clone();
        self.generics = c.generics.clone();
        self.exported.push(c.name.clone());
        self.out.push_str("\n\n");
        self.line(0, &format!("class {}:", c.name));
        self.constructor(&c.name, &c.fields, None);
    }

    /// The dictionaries of the trait implementations of the types other than
    /// the [test types](Module::test_types), classes of static methods.
    fn dicts(&mut self) {
        let m = self.m;

        for (tr, of) in m.dicts.iter().filter(|(_, of)| !m.test_types.contains(of)) {
            let Some(impls) = m.classes.get(of).and_then(|c| c.trait_impls.get(tr)) else {
                continue;
            };
            let name = dict_global(of, tr);
            self.exported.push(name.clone());
            self.out.push_str("\n\n");
            self.line(0, &format!("class {name}:"));

            for (i, f) in impls.iter().enumerate() {
                let mut f = f.clone();

                if f.recv.is_some() {
                    f.params.insert(0, ("self_".into(), self.self_ty(of)));
                }

                if i > 0 {
                    self.out.push('\n');
                }

                self.this = "self_";
                self.func(&f, 1, Kind::Static);
                self.this = "self";
            }
        }
    }

    /// The dictionaries of the trait implementations of the
    /// [test types](Module::test_types): instances of a class deriving the
    /// trait's abstract class.
    fn test_dicts(&mut self) {
        let m = self.m;

        for (tr, of, impls) in m.test_dicts() {
            let name = dict_global(of, tr);
            self.out.push_str("\n\n");
            self.line(0, &format!("class _{name}({tr}):"));

            for (i, f) in impls.iter().enumerate() {
                if i > 0 {
                    self.out.push('\n');
                }

                if f.recv.is_some() {
                    self.current = name.clone();
                    self.unsupported(&format!("the method `{}` with a receiver", f.name));
                }

                self.func(f, 1, Kind::Method);
            }

            self.out.push_str("\n\n");
            self.line(0, &format!("{name} = _{name}()"));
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
                self.exported.push(f.name.clone());
                self.out.push_str("\n\n");
                self.func(&f, 0, Kind::Free);
            }
        }
    }

    pub(crate) fn class(&mut self, c: &Class) {
        let is_error = c.name.ends_with("Error");
        let base = if is_error { "(Exception)" } else { "" };
        self.current = c.name.clone();
        self.class = c.name.clone();
        self.generics = c.generics.clone();
        self.exported.push(c.name.clone());
        self.out.push_str("\n\n");
        self.line(0, &format!("class {}{base}:", c.name));
        let mut members = 0;

        if !c.fields.is_empty() || is_error {
            let message = is_error.then(|| {
                if c.methods
                    .iter()
                    .any(|f| f.name == "to_string" && f.recv.is_some())
                {
                    "self.to_string()"
                } else {
                    ""
                }
            });
            self.constructor(&c.name, &c.fields, message);
            members += 1;
        }

        for f in &c.methods {
            let mut f = f.clone();
            f.generics.splice(0..0, c.generics.iter().cloned());

            if members > 0 {
                self.out.push('\n');
            }

            let kind = if f.recv.is_some() {
                Kind::Method
            } else {
                Kind::Static
            };
            self.func(&f, 1, kind);
            members += 1;
        }

        if members == 0 {
            self.line(1, "pass");
        }
    }

    /// The attribute of the field of an instance of the class: `_name`
    /// where the class has a method of the name.
    fn attribute(&self, class: Option<&str>, name: &str) -> String {
        let member = py_member(name);

        match class.and_then(|c| self.m.classes.get(c)) {
            Some(c) if c.methods.iter().any(|f| f.name == name) => format!("_{member}"),
            _ => member,
        }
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
        let entries = self.helper("entries");
        let object = self.expr(value);
        format!(
            "[({}, {}) for e in {entries}({object})]",
            self.caller_value(k, "e[0]"),
            self.caller_value(v, "e[1]")
        )
    }

    /// The value `v` of a caller's object as `ty`: converted by its
    /// normalizer, `None` as `None`.
    fn caller_value(&self, ty: &Ty, v: &str) -> String {
        match ty {
            Ty::Option(inner) => {
                format!("(None if {v} is None else {})", self.caller_value(inner, v))
            }
            Ty::Named(n, _) if self.accepted.contains_key(n) => {
                format!("try_{}({v})", normalizer(n))
            }
            _ => v.into(),
        }
    }
}

/// How a function is declared.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A module-level function.
    Free,
    /// An instance method, with `self`.
    Method,
    /// A `@staticmethod` of a class.
    Static,
}

// ── Free helpers ─────────────────────────────────────────────────────────

/// Whether the `let` of the value is annotated: mypy cannot infer the type
/// of a `None` or an empty list.
fn needs_annotation(value: &Expr) -> bool {
    match &value.k {
        K::Variant { en, payload, .. } => en == "Option" && payload.is_none(),
        K::Array(items) => items.is_empty(),
        _ => false,
    }
}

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

/// Whether the type has no generics or unknowns.
fn is_concrete(ty: &Ty) -> bool {
    match ty {
        Ty::Param(_) | Ty::Unknown | Ty::SelfTy => false,
        Ty::List(inner) | Ty::Option(inner) | Ty::Ref(inner) => is_concrete(inner),
        Ty::Tuple(items) | Ty::Named(_, items) => items.iter().all(is_concrete),
        _ => true,
    }
}

/// The alternatives of the guard: the `isinstance` tests of the classes
/// merged into the first.
fn merged_guards(guards: &[String]) -> Vec<String> {
    let class = |g: &str| {
        g.strip_prefix("isinstance(v, ")
            .and_then(|g| g.strip_suffix(')'))
            .filter(|c| !c.contains([',', '(', ' ']))
            .map(str::to_owned)
    };
    let classes: Vec<String> = guards.iter().filter_map(|g| class(g)).collect();
    let mut out = Vec::new();
    let mut merged = false;

    for g in guards {
        match class(g) {
            Some(_) if classes.len() > 1 => {
                if !merged {
                    out.push(format!("isinstance(v, ({}))", classes.join(", ")));
                    merged = true;
                }
            }
            _ => out.push(format!("({g})")),
        }
    }

    out
}

/// The union of the types, `Any` when one is.
fn union(types: Vec<String>) -> String {
    let mut atoms: Vec<&str> = Vec::new();

    for t in &types {
        for a in alternatives(t) {
            if !atoms.contains(&a) {
                atoms.push(a);
            }
        }
    }

    if atoms.is_empty() || atoms.contains(&"Any") {
        return "Any".into();
    }

    if atoms.contains(&"object") {
        return "object".into();
    }

    if atoms.contains(&"float") {
        atoms.retain(|a| *a != "int");
    }

    atoms.join(" | ")
}

/// The alternatives of a union type, separated by `|` outside its brackets.
fn alternatives(ty: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut start = 0;

    for (i, c) in ty.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            '|' if depth == 0 => {
                out.push(ty[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }

    out.push(ty[start..].trim());
    out
}

/// The lambda `a` in parentheses, to be called.
fn paren_lambda(a: &str) -> String {
    if a.starts_with("lambda") {
        format!("({a})")
    } else {
        a.to_owned()
    }
}

/// The name, with a trailing `_` when it is a keyword.
pub(crate) fn py_name(name: &str) -> String {
    if KEYWORDS.contains(&name) {
        format!("{name}_")
    } else {
        name.to_owned()
    }
}

/// The attribute of a field: a tuple field `0` is `_0`.
pub(crate) fn py_member(name: &str) -> String {
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{name}")
    } else {
        py_name(name)
    }
}

/// The name of a local or a parameter, with a trailing `_` when it is a
/// keyword or a name the code calls.
pub(crate) fn py_local(name: &str) -> String {
    if RESERVED.contains(&name) {
        format!("{name}_")
    } else {
        py_name(name)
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

/// Whether the body reads a bound local.
fn binds_used(binds: &[(String, Expr)], body: &[Expr]) -> bool {
    binds.iter().any(|(name, _)| {
        body.iter()
            .any(|s| s.any(&|e| matches!(&e.k, K::Local(x) if x == name)))
    })
}

/// The type of the first use of the local in the body.
fn local_ty(body: &[Expr], name: &str) -> Option<Ty> {
    let mut found = None;
    let mut body = body.to_vec();
    rewrite_body(&mut body, &mut |e| {
        if found.is_none()
            && let K::Local(n) = &e.k
            && n == name
        {
            found = Some(e.ty.clone());
        }
    });
    found
}

/// The locals of the enclosing function a closure body assigns: its
/// `nonlocal`s.
fn assigned_captures(params: &[String], body: &[Expr]) -> Vec<String> {
    let mut assigned = BTreeSet::new();
    let mut bound: BTreeSet<String> = params.iter().cloned().collect();
    let mut body = body.to_vec();
    rewrite_body(&mut body, &mut |e| match &e.k {
        K::Assign { place, .. } => {
            if let K::Local(n) = &place.k {
                assigned.insert(n.clone());
            }
        }
        K::Let { name, .. } => {
            bound.insert(name.clone());
        }
        K::Closure { params, .. } => bound.extend(params.iter().cloned()),
        _ => {}
    });
    assigned.difference(&bound).map(|n| py_local(n)).collect()
}

/// The string literal, double quoted with escapes.
pub(crate) fn py_string(s: &str) -> String {
    let mut out = String::from("\"");

    for c in s.chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            '\r' => out += "\\r",
            c if c.is_control() => out += &format!("\\u{:04x}", u32::from(c)),
            c => out.push(c),
        }
    }

    out + "\""
}

/// Whether the statement has no expression form.
fn is_block_statement(e: &Expr) -> bool {
    match &e.k {
        K::Let { .. }
        | K::Assign { .. }
        | K::IfLet { .. }
        | K::Match { .. }
        | K::While { .. }
        | K::Throw(_)
        | K::Return(None) => true,
        K::Call {
            callee: Callee::Intrinsic(Intrinsic::Assert | Intrinsic::AssertEq | Intrinsic::AssertNe),
            ..
        } => true,
        K::If { then, els, .. } => then.len() != 1 || els.as_ref().is_none_or(|e| e.len() != 1),
        K::Return(Some(value)) => is_block_statement(value),
        _ => false,
    }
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

    fn config() -> PythonConfig {
        PythonConfig {
            header: "# header".into(),
            runtime: ".runtime".into(),
            imports: Vec::new(),
        }
    }

    fn emitted(source: &str, traits: &[&str], data: &[&str]) -> Python {
        let (mut m, errors) = lower(source, traits, data);
        assert_eq!(errors, Vec::<String>::new());
        passes(&mut m);
        Emitter::new(&m, &config()).module()
    }

    fn emitted_tests(source: &str, tests: &str, data: &[&str]) -> Python {
        let (mut m, errors) = tested(source, &[], tests, data);
        assert_eq!(errors, Vec::<String>::new());
        passes(&mut m);
        Emitter::new(&m, &config()).tests()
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
            fn tests_should_be_pytest_functions_with_assertions_and_variables() {
                let py = emitted_tests(
                    "pub struct Root;",
                    "#[test]\nfn t() { assert_eq!(1, 1); }",
                    &[],
                );

                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\n\ndef test_t() -> None:\n    assert 1 == 1\n"
                );
            }

            #[test]
            fn tests_should_emit_the_builder_calls_and_data_types() {
                let py = emitted_tests(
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
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\n\ndef test_first() -> None:\n    r = Root.new()\n    assert r.q() == Q(n=1)\n\n\ndef test_second() -> None:\n    a = into_A((1, 2))\n    n = E_get(E.X)\n    raise RuntimeError(\"p\")\n"
                );
                assert_eq!(py.unsupported, Vec::<String>::new());
            }

            #[test]
            fn tests_should_build_the_variants_of_the_normalized_enums_through_their_constructors()
            {
                let py = emitted_tests(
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
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\n\ndef test_t() -> None:\n    r = Root.new()\n    assert r.id(V.Id(1)) == V.Id(1)\n    assert r.id(V.Name(\"a\")) != V.None_()\n    w = W.P(1)\n"
                );
                assert!(py.unsupported.is_empty());
            }

            #[test]
            fn tests_should_emit_the_methods_of_the_options_lists_and_strings() {
                let py = emitted_tests(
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
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport urllib.parse\n\nfrom .runtime import find, map_some, unwrap\n\n\ndef test_checks() -> None:\n    o = 1\n    v = [2, 1]\n    a = unwrap(o)\n    assert (o is not None)\n    assert o is not None\n    d = map_some(o, lambda x: x + 1)\n    f = find(v, lambda x: x == 1)\n    assert any(x == 1 for x in v)\n    assert all(x > 0 for x in v)\n    v.sort(key=lambda x: x)\n    r = v.pop(0)\n    u = urllib.parse.quote(\"a b\", safe=\"\")\n    assert 1 != 2\n"
                );
                assert_eq!(py.unsupported, Vec::<String>::new());
            }

            #[test]
            fn tests_should_emit_the_suites_as_flat_snake_case_functions() {
                let (mut m, _) = suite(
                    "pub struct Root;\nimpl Root { pub fn new() -> Root { Root } }",
                    SUITE,
                );
                route_passes(&mut m);
                m.tests.rotate_left(1);

                let py = Emitter::new(&m, &config()).tests();

                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport pytest\n\nfrom .runtime import unwrap_err\n\n\ndef test_login_logs_in() -> None:\n    server = Server.new()\n    status = server.api.login()\n    name = next_name(\"user\")\n    agent = Helpers.agent()\n    pair = unsupported()\n    port = unsupported()\n    assert status != 0\n\n\ndef test_login_fails() -> None:\n    server = Server.new()\n    status = unwrap_err(lambda: server.api.fail(), ApiError).status\n    code = unwrap_err(lambda: server.api.ping(), ApiError).status\n    root = Root.new()\n    assert len(server.address()) == 0\n\n\ndef test_logout_logs_out() -> None:\n    server = Server.new()\n    assert server.dir != \"admin\"\n\n\n@pytest.mark.skip(reason=\"needs a server\")\ndef test_status() -> None:\n    pass\n"
                );
                assert_eq!(
                    py.unsupported,
                    [
                        "login::logs_in: `/* unsupported: unknown function `Pair` */`",
                        "login::logs_in: `/* unsupported: unknown path `PORT` */`"
                    ]
                );
            }

            #[test]
            fn tests_should_import_the_modules_and_the_runtime_sorted() {
                let (mut m, errors) = tested(
                    "pub struct Root;",
                    &[],
                    "#[test]\nfn t() { let o: Option<u64> = None; o.unwrap(); }",
                    &[],
                );
                assert_eq!(errors, Vec::<String>::new());
                passes(&mut m);

                let config = PythonConfig {
                    runtime: "agdb_api._runtime".into(),
                    imports: vec!["test_server".into(), "agdb_api".into()],
                    ..config()
                };

                let py = Emitter::new(&m, &config).tests();

                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nfrom agdb_api import *\nfrom agdb_api._runtime import unwrap\nfrom test_server import *\n\n\ndef test_t() -> None:\n    o: int | None = None\n    unwrap(o)\n"
                );
            }

            #[test]
            fn tests_should_skip_the_ignored_tests() {
                let py = emitted_tests(
                    "pub struct Root;",
                    "#[test]\n#[ignore]\nfn t() {}\n#[test]\n#[ignore = \"slow\"]\nfn u() {}",
                    &[],
                );

                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport pytest\n\n\n@pytest.mark.skip(reason=\"ignored\")\ndef test_t() -> None:\n    pass\n\n\n@pytest.mark.skip(reason=\"slow\")\ndef test_u() -> None:\n    pass\n"
                );
            }

            #[test]
            fn tests_should_emit_the_dictionaries_of_the_test_types_as_instances_before_the_tests()
            {
                let (tests, module) = with_test_dict(Vec::new());

                assert_eq!(
                    tests.code,
                    "# header\n\nfrom __future__ import annotations\n\n\nclass _S_Refl(Refl):\n    def s(self) -> int:\n        return 2\n\n\nS_Refl = _S_Refl()\n\n\ndef test_t() -> None:\n    assert Root.new().stat(S_Refl) == 2\n"
                );
                assert_eq!(tests.unsupported, Vec::<String>::new());
                assert!(!module.code.contains("S_Refl"));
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
            fn with_test_dict(extra: Vec<Func>) -> (Python, Python) {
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
                    Emitter::new(&m, &config()).tests(),
                    Emitter::new(&m, &config()).module(),
                )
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
                    "# header\n\nfrom __future__ import annotations\n\n\nclass Root:\n    def f(self, s: str) -> str:\n        return s.lower()\n\n\n__all__ = [\"Root\"]\n"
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
                    "# header\n\nfrom __future__ import annotations\n\n\nclass Root:\n    def f(self, s: str) -> str:\n        a = s.rstrip(\"/\")\n        b = s.rstrip(\"x\")\n        c = unsupported()\n        d = unsupported()\n        e = unsupported()\n        f = unsupported()\n        return a + b + c + d + e + f\n\n\n__all__ = [\"Root\"]\n"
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
                    str_("a\"\\$\n\t\r\0b"),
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
                let into_y = case(
                    "into_Y",
                    "Y",
                    vec![(
                        Ty::Str,
                        bind(),
                        binary("+", v(Ty::Str), Expr::local("value0", Ty::Str)),
                    )],
                );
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

                let py = Emitter::new(&m, &config()).module();

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(py.notes, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nfrom collections.abc import Callable\nfrom types import SimpleNamespace\nfrom typing import Any, TypeGuard, cast\n\nfrom .runtime import entries, unwrap_err\n\n\nclass C_Tr:\n    @staticmethod\n    def add(n: int) -> int:\n        return n\n\n    @staticmethod\n    def sub(n: int) -> int:\n        return n\n\n\ndef is_into_X(v: object) -> TypeGuard[int | str | Callable[..., Any] | X]:\n    return ((isinstance(v, int) and not isinstance(v, bool))) or isinstance(v, (str, X)) or (is_into_Y(v)) or (True)\n\n\ndef into_X(v: int | str | Callable[..., Any] | X) -> X:\n    if (isinstance(v, int) and not isinstance(v, bool)):\n        return X.P(v)\n    if isinstance(v, str):\n        return v\n    if isinstance(v, X):\n        return v\n    if is_into_Y(v):\n        value3: str = cast(Any, v)\n        return value3\n    value4: Callable[..., Any] = cast(Any, v)\n    return value\n\n\ndef try_into_X(v: object) -> X:\n    if is_into_X(v):\n        return into_X(v)\n    raise TypeError(\"no X of \" + type(v).__name__)\n\n\ndef is_into_Y(v: object) -> TypeGuard[str]:\n    return (isinstance(v, str))\n\n\ndef into_Y(v: str) -> Any:\n    value00: str = cast(Any, v)\n    return value00 + value0\n\n\ndef S_get(self: S) -> None:\n    def _closure0() -> S:\n        z = self\n        z\n    _closure0\n\n\nclass Root:\n    @staticmethod\n    def rest(b: bool, n: str, l: list[int], s: S, f: Callable[..., Any], o: Any) -> None:\n        \"a\\\"\\\\$\\n\\t\\r\\u0000b\"\n        \"x\" + (\"true\" if b else \"false\")\n        S.V(a=1)\n        s\n        SimpleNamespace(a=1)\n        \"n\"\n        C_Tr.add(3)\n        D(a=1).a\n        (1 + 2) - 3\n        \"a\" + \"b\"\n        len(\"t\")\n        d._0\n        n == \"n\"\n        l == []\n        unwrap_err(lambda: b, BaseException)\n        for i in l:\n            i\n        def _closure1() -> Any:\n            if isinstance(s, S_V):\n                q = s.a\n                q\n            if n == \"a\":\n                1\n            else:\n                m = n\n                m\n            def _closure2(y: int) -> int:\n                w = y\n                w\n            _closure2\n        _closure1\n        [(try_into_X(e[0]), (None if e[1] is None else try_into_X(e[1]))) for e in entries(o)]\n\n\n__all__ = [\"C_Tr\", \"Root\", \"S_get\", \"into_X\", \"into_Y\", \"is_into_X\", \"is_into_Y\", \"try_into_X\"]\n"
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

                let py = Emitter::new(&m, &config()).module();

                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport abc\nfrom typing import Any\n\nfrom .runtime import expect, last, pop, unwrap_or\n\n\nclass Refl(abc.ABC):\n    @abc.abstractmethod\n    def make(self, n: int) -> Any: ...\n\n\nclass Root:\n    def exprs(self, b: bool, l: list[int | None], e: E, t: tuple[int, str], s: Any, o: object, r: int, n: D, dict: Refl, x: object, pp: Any) -> None:\n        1.5\n        True\n        E.A()\n        t[0]\n        e[0]\n        root._0\n        e.value\n        l[0]\n        b == True\n        len(l) != 0\n        not b\n        y = (1 if b else 2)\n        def _closure0(x: Any) -> Any:\n            z = x\n            return x\n        _closure0\n        lambda: D(a=1)\n        unsupported()\n        E_f(e, 1)\n        E_g(e)\n        Root.new(1)\n        ext(1)\n        unsupported()\n        unsupported()\n        list(l)\n        pop(l)\n        last(l)\n        len(l)\n        l.extend(l)\n        unwrap_or(l, 0)\n        expect(l, \"e\")\n        unsupported()\n        unsupported()\n        unsupported()\n        unsupported()\n        r = 1\n        r = 2\n        a: list[int] = []\n        u: list[Any] = []\n        c = D(a=1)\n        cu = D(a=1)\n        v = E.B(1)\n        n = None\n        3\n        if b:\n            4\n        if b:\n            5\n        else:\n            6\n        if b:\n            7\n        elif b != True:\n            8\n        if isinstance(e, E_A):\n            9\n        if isinstance(e, E_B):\n            p = e.value\n            return p\n        if True:\n            10\n        while b:\n            pass\n        while b:\n            11\n        if isinstance(e, E_A):\n            12\n        elif e == 1:\n            13\n        else:\n            w = e\n            return w\n        if isinstance(e, E_A):\n            14\n        else:\n            15\n        return None\n\n    @staticmethod\n    def new() -> Root:\n        pass\n\n\n__all__ = [\"Refl\", \"Root\"]\n"
                );
                assert_eq!(py.notes, Vec::<String>::new());
                assert_eq!(
                    py.unsupported,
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
                        (Ty::Ref(Box::new(Ty::Str)), bind(), v(Ty::Unknown)),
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

                let py = Emitter::new(&m, &config()).module();

                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport abc\nfrom typing import Any, cast\n\nfrom .runtime import is_record\n\n\nclass Refl(abc.ABC):\n    pass\n\n\nclass C_Tr:\n    @staticmethod\n    def add(n: int) -> int:\n        return n\n\n\ndef is_into_X(v: object) -> bool:\n    return isinstance(v, (bool, float, str, X, U, D, Nope, Y_P, Y_Q, Y_R)) or ((isinstance(v, int) and not isinstance(v, bool))) or ((isinstance(v, list) and all((isinstance(x, int) and not isinstance(x, bool)) for x in v))) or ((isinstance(v, tuple) and len(v) == 2 and isinstance(v[0], str) and (isinstance(v[1], int) and not isinstance(v[1], bool)))) or ((isinstance(v, list) and all(isinstance(x, U) for x in v))) or (is_into_Z(v)) or (is_record(v)) or (v is None)\n\n\ndef into_X(v: Any) -> X:\n    if isinstance(v, bool):\n        return X.B(v)\n    if (isinstance(v, int) and not isinstance(v, bool)):\n        return X.P(v)\n    if isinstance(v, float):\n        return v\n    if isinstance(v, str):\n        return v\n    if (isinstance(v, list) and all((isinstance(x, int) and not isinstance(x, bool)) for x in v)):\n        value4: list[int] = cast(Any, v)\n        return value4\n    if (isinstance(v, tuple) and len(v) == 2 and isinstance(v[0], str) and (isinstance(v[1], int) and not isinstance(v[1], bool))):\n        value5: tuple[str, int] = cast(Any, v)\n        return value5\n    if (isinstance(v, list) and all(isinstance(x, U) for x in v)):\n        value6: list[U] = cast(Any, v)\n        return value6\n    if isinstance(v, X):\n        return v\n    if isinstance(v, U):\n        return v\n    if isinstance(v, D):\n        return v\n    if isinstance(v, Nope):\n        return v\n    if isinstance(v, Y_P):\n        return X.P(v.value)\n    if isinstance(v, Y_Q):\n        return X.P(v.value)\n    if isinstance(v, Y_R):\n        return X.P(0)\n    if is_into_Z(v):\n        value14: Any = cast(Any, v)\n        return value14\n    if is_record(v):\n        value15: object = cast(Any, v)\n        return value15\n    value16: None = cast(Any, v)\n    return value16\n\n\ndef is_into_Z(v: object) -> bool:\n    return ((isinstance(v, list) and all(is_into_X(x) for x in v))) or ((isinstance(v, tuple) and len(v) == 1 and is_into_X(v[0]))) or isinstance(v, (Z, str)) or ((v is None or is_into_X(v)))\n\n\ndef into_Z(v: Any) -> Z:\n    if (isinstance(v, list) and all(is_into_X(x) for x in v)):\n        value0: list[Any] = cast(Any, v)\n        return value0\n    if (isinstance(v, tuple) and len(v) == 1 and is_into_X(v[0])):\n        value1: tuple[Any] = cast(Any, v)\n        return value1\n    if isinstance(v, Z):\n        return v\n    if (v is None or is_into_X(v)):\n        value3: Any = cast(Any, v)\n        return value3\n    value4: str = cast(Any, v)\n    return value4\n\n\ndef D_get(self: D) -> int:\n    return self.a\n\n\ndef D_make() -> D:\n    return 1\n\n\n__all__ = [\"C_Tr\", \"D_get\", \"D_make\", \"Refl\", \"into_X\", \"into_Z\", \"is_into_X\", \"is_into_Z\"]\n"
                );
                assert_eq!(
                    py.notes,
                    [
                        "X: `i64` has the Python representation of an earlier arm, dropped",
                        "X: `u8` has the Python representation of an earlier arm, dropped",
                        "X: `str` has the Python representation of an earlier arm, dropped",
                        "X: `Vec<u64>` has the Python representation of an earlier arm, dropped"
                    ]
                );
                assert_eq!(
                    py.unsupported,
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
                    builders: vec!["Root".into(), "PlainError".into()],
                    records: ["R".to_owned(), "R0".to_owned()].into_iter().collect(),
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
                        class("R0", Vec::new(), Vec::new()),
                        class("PlainError", vec![("code", Ty::Int("u64"))], Vec::new()),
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
                        vec![
                            Func::new("f", vec![("p".into(), t())], Ty::Int("u64"), Vec::new()),
                            Func::new("g", Vec::new(), Ty::Unit, Vec::new()),
                        ],
                    )]
                    .into_iter()
                    .collect(),
                    ..Module::default()
                };
                let config = PythonConfig {
                    imports: vec![".types".into()],
                    ..config()
                };

                let py = Emitter::new(&m, &config).module();

                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport abc\nfrom typing import Any, cast\n\nfrom .runtime import entries, expect\nfrom .types import *\n\n\nclass Tr(abc.ABC):\n    @abc.abstractmethod\n    def f(self, p: Any) -> int: ...\n\n    @abc.abstractmethod\n    def g(self) -> None: ...\n\n\nclass R:\n    def __init__(self, a: float, b: Any) -> None:\n        self.a = a\n        self.b = b\n\n\nclass R0:\n    def __init__(self) -> None:\n        pass\n\n\nclass D_Tr:\n    @staticmethod\n    def id(self_: D, p: Any) -> Any:\n        return p\n\n\ndef into_K(v: int | E) -> K:\n    if (isinstance(v, int) and not isinstance(v, bool)):\n        return K.Kt(v)\n    value1: E = cast(Any, v)\n    return 1\n\n\nclass Root:\n    def rest(self, b: bool, into: int | E) -> None:\n        A.B\n        x.y\n        d.a\n        D(a=1)\n        d\n        d\n        int(1)\n        float(1)\n        1\n        1\n        1\n        \"\"\n        \"a'b\" + str(x) + str(1)\n        D_make(1)\n        l.append(1)\n        expect(l, \"e\").append(2)\n        s * 2\n        list(map(lambda: 1, l))\n        E.B(1)\n        I.A()\n        [(e[0], e[1]) for e in entries(d)]\n        def _closure0() -> Any:\n            z = 1\n        _closure0\n        lambda: (1 if b else 2)\n        def _closure1() -> Any:\n            if b:\n                1\n        _closure1\n        if b:\n            3\n        else:\n            4\n        if o is not None:\n            y = o\n            return y\n        if o is None:\n            return y\n\n    def empty(self) -> None:\n        pass\n\n    def param(self, p: Any) -> Any:\n        return p\n\n\nclass PlainError(Exception):\n    def __init__(self, code: int) -> None:\n        self.code = code\n        super().__init__()\n\n\n__all__ = [\"R0\", \"D_Tr\", \"PlainError\", \"R\", \"Root\", \"Tr\", \"into_K\"]\n"
                );
                assert_eq!(py.notes, Vec::<String>::new());
                assert_eq!(py.unsupported, Vec::<String>::new());
            }

            #[test]
            fn module_should_emit_a_simple_builder_without_runtime_helpers() {
                let py = emitted(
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
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\n\nclass Root:\n    def n(self) -> int:\n        return 1\n\n\n__all__ = [\"Root\"]\n"
                );
            }

            #[test]
            fn module_should_unwrap_the_options_of_the_lists_without_their_fallback() {
                let py = emitted(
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

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nfrom .runtime import expect, find, last, map_some, pop, unwrap, unwrap_or\n\n\nclass Root:\n    def __init__(self, l: list[int], o: int | None) -> None:\n        self.l = l\n        self.o = o\n\n    def f(self, n: int) -> int:\n        if len(self.l) > 1:\n            a = unwrap_or(pop(self.l), 0)\n            b = unwrap_or(pop(self.l), 0)\n            return a + b\n        if len(self.l) > 0:\n            return expect(map_some(pop(self.l), lambda x: x + 1), \"e\")\n        if len(self.l) > n:\n            return expect(pop(self.l), \"e\")\n        if n > 1:\n            return unwrap(last(self.l))\n        c = expect(find(self.l, lambda x: x > 1), \"e\")\n        d = map_some(find(self.l, lambda x: x > 2), lambda x: x + 1)\n        e = unwrap(self.o)\n        return (c + expect(d, \"e\")) + e\n\n\n__all__ = [\"Root\"]\n"
                );
            }

            #[test]
            fn module_should_emit_the_normalizer_tests_the_accepted_types_do_not_imply() {
                let py = emitted(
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

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nfrom collections.abc import Sequence\nfrom typing import Any, TypeGuard, cast\n\n\ndef into_A(v: A | tuple[V | int, V | int] | Sequence[int] | tuple[str, int, int]) -> A:\n    if (isinstance(v, tuple) and len(v) == 2 and is_into_V(v[0]) and is_into_V(v[1])):\n        value0: tuple[V | int, V | int] = cast(Any, v)\n        return A(v=into_V(value0[0]))\n    if (isinstance(v, tuple) and len(v) == 3 and isinstance(v[0], str) and (isinstance(v[1], int) and not isinstance(v[1], bool)) and (isinstance(v[2], int) and not isinstance(v[2], bool))):\n        value1: tuple[str, int, int] = cast(Any, v)\n        return A(v=V(n=value1[1]))\n    if (isinstance(v, list) and all((isinstance(x, int) and not isinstance(x, bool)) for x in v)):\n        value2: list[int] = cast(Any, v)\n        return A(v=V(n=1))\n    value3: A = cast(Any, v)\n    return value3\n\n\ndef is_into_V(v: object) -> TypeGuard[V | int]:\n    return ((isinstance(v, int) and not isinstance(v, bool))) or (isinstance(v, V))\n\n\ndef into_V(v: V | int) -> V:\n    if (isinstance(v, int) and not isinstance(v, bool)):\n        return V(n=v)\n    value1: V = cast(Any, v)\n    return value1\n\n\ndef into_Vs(v: Sequence[V] | int | Sequence[V | int]) -> list[V]:\n    if (isinstance(v, int) and not isinstance(v, bool)):\n        return [V(n=1)]\n    if (isinstance(v, list) and all(isinstance(x, V) for x in v)):\n        value1: list[V] = cast(Any, v)\n        return value1\n    value2: list[V | int] = cast(Any, v)\n    return [into_V(x0) for x0 in value2]\n\n\nclass Root:\n    def a(self, v: A | tuple[V | int, V | int] | Sequence[int] | tuple[str, int, int]) -> A:\n        return into_A(v)\n\n    def vs(self, v: Sequence[V] | int | Sequence[V | int]) -> list[V]:\n        return into_Vs(v)\n\n\n__all__ = [\"Root\", \"into_A\", \"into_V\", \"into_Vs\", \"is_into_V\"]\n"
                );
            }

            #[test]
            fn module_should_emit_the_serialized_names_of_the_wire_types() {
                let py = emitted(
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
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\n\nclass Root:\n    pass\n\n\n__all__ = [\"Root\"]\n"
                );
            }

            #[test]
            fn module_should_hoist_the_block_closures_as_typed_nested_functions() {
                let u64_ = || Ty::Int("u64");
                let local = |n: &str| Expr::local(n, Ty::Int("u64"));
                let assign = |place: Expr, value: Expr| {
                    Expr::new(K::Assign {
                        place: place.boxed(),
                        value: value.boxed(),
                    })
                };
                let closure = |params: &[&str], body: Vec<Expr>| {
                    Expr::new(K::Closure {
                        params: params.iter().map(|p| (*p).to_owned()).collect(),
                        body,
                    })
                };
                let add = Expr::typed(
                    K::Binary {
                        op: "+",
                        l: local("len").boxed(),
                        r: local("x").boxed(),
                    },
                    u64_(),
                );
                let body = vec![
                    let_("len", int(0)),
                    let_(
                        "add",
                        closure(
                            &["x"],
                            vec![
                                assign(local("len"), add),
                                assign(
                                    Expr::typed(K::This, Ty::named("Root")).field("n", u64_()),
                                    local("x"),
                                ),
                                ret(local("len")),
                            ],
                        ),
                    ),
                    let_(
                        "own",
                        closure(
                            &["y"],
                            vec![
                                let_("z", local("y")),
                                assign(local("z"), int(1)),
                                assign(local("y"), int(2)),
                                closure(
                                    &["w"],
                                    vec![assign(local("w"), int(3)), let_("k", int(4))],
                                ),
                            ],
                        ),
                    ),
                    closure(&["p"], vec![let_("q", int(1))]),
                    ret(local("len")),
                ];
                let f = Func {
                    recv: Some(Recv::Ref),
                    ..Func::new("f", Vec::new(), u64_(), body)
                };
                let m = Module {
                    root: "Root".into(),
                    builders: vec!["Root".into()],
                    classes: [class("Root", vec![("n", u64_())], vec![f])]
                        .into_iter()
                        .collect(),
                    ..Module::default()
                };

                let py = Emitter::new(&m, &config()).module();

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nfrom typing import Any\n\n\nclass Root:\n    def __init__(self, n: int) -> None:\n        self.n = n\n\n    def f(self) -> int:\n        len_ = 0\n        def _closure0(x: int) -> int:\n            nonlocal len_\n            len_ = len_ + x\n            self.n = x\n            return len_\n        add = _closure0\n        def _closure1(y: int) -> Any:\n            z = y\n            z = 1\n            y = 2\n            def _closure2(w: int) -> Any:\n                w = 3\n                k = 4\n            _closure2\n        own = _closure1\n        def _closure3(p: Any) -> Any:\n            q = 1\n        _closure3\n        return len_\n\n\n__all__ = [\"Root\"]\n"
                );
            }

            #[test]
            fn module_should_emit_the_operators_negations_and_prefixes() {
                let py = emitted(
                    r#"
                    pub struct Root { pub o: Option<u64>, pub s: String }
                    impl Root {
                        pub fn f(&self, a: u64, b: f64, t: &str) -> bool {
                            let x = !(a == 1);
                            let y = !self.o.is_some();
                            let z = self.o.is_none();
                            let w = self.s.starts_with("a") || self.s.starts_with("b");
                            let v = self.s.starts_with("a") || t.starts_with("b");
                            let u = a == 2 || self.s.starts_with("b");
                            let r = self.s.starts_with("a") || a == 2;
                            let q = a / 2 > 1 && b / 2.0 > 1.0;
                            let p = if a > 1 { 1 } else { panic!("p") };
                            let f = false;
                            x && y && z && w && v && u && r && q && f && self.g(if a > 1 { 1 } else { 2 }) && p > 0
                        }
                        pub fn g(&self, n: u64) -> bool {
                            n > 1
                        }
                    }
                    "#,
                    &[],
                    &[],
                );

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nfrom .runtime import panic\n\n\nclass Root:\n    def __init__(self, o: int | None, s: str) -> None:\n        self.o = o\n        self.s = s\n\n    def f(self, a: int, b: float, t: str) -> bool:\n        x = a != 1\n        y = self.o is None\n        z = (self.o is None)\n        w = self.s.startswith((\"a\", \"b\"))\n        v = self.s.startswith(\"a\") or t.startswith(\"b\")\n        u = (a == 2) or self.s.startswith(\"b\")\n        r = self.s.startswith(\"a\") or (a == 2)\n        q = ((a // 2) > 1) and ((b / 2.0) > 1.0)\n        p = (1 if a > 1 else panic(\"p\"))\n        f = False\n        return (((((((((x and y) and z) and w) and v) and u) and r) and q) and f) and self.g(1 if a > 1 else 2)) and (p > 0)\n\n    def g(self, n: int) -> bool:\n        return n > 1\n\n\n__all__ = [\"Root\"]\n"
                );
            }

            #[test]
            fn module_should_assert_the_variant_of_the_last_arm_reading_its_payload() {
                let py = emitted(
                    r#"
                    pub struct Root;
                    pub enum E { A(u64), B(u64), C }
                    pub enum U { A, B }
                    impl Root {
                        pub fn f(&self, e: E, u: U) -> u64 {
                            match u {
                                U::A => {}
                                U::B => {}
                            }
                            match e {
                                E::A(a) => a,
                                E::C => 0,
                                E::B(b) => b,
                            }
                        }
                        pub fn g(&self, e: E) -> u64 {
                            match e {
                                E::A(a) => a,
                                E::B(_) => 1,
                                _ => 0,
                            }
                        }
                    }
                    "#,
                    &[],
                    &["E", "U"],
                );

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\n\nclass Root:\n    def f(self, e: E, u: U) -> int:\n        if u == U.A:\n            pass\n        else:\n            pass\n        if isinstance(e, E_A):\n            a = e.value\n            return a\n        elif isinstance(e, E_C):\n            return 0\n        else:\n            assert isinstance(e, E_B)\n            b = e.value\n            return b\n\n    def g(self, e: E) -> int:\n        if isinstance(e, E_A):\n            a = e.value\n            return a\n        elif isinstance(e, E_B):\n            return 1\n        else:\n            return 0\n\n\n__all__ = [\"Root\"]\n"
                );
            }

            #[test]
            fn module_should_accept_the_ints_of_a_union_with_a_float_as_floats() {
                let py = emitted(
                    r#"
                    pub struct Root;
                    pub struct N { pub f: f64 }
                    impl From<u64> for N {
                        fn from(v: u64) -> Self { N { f: 1.0 } }
                    }
                    impl From<f64> for N {
                        fn from(f: f64) -> Self { N { f } }
                    }
                    impl From<Option<String>> for N {
                        fn from(s: Option<String>) -> Self { N { f: 0.0 } }
                    }
                    impl From<&str> for N {
                        fn from(s: &str) -> Self { N { f: 2.0 } }
                    }
                    impl Root {
                        pub fn n<T: Into<N>>(&self, v: T) -> N { v.into() }
                    }
                    "#,
                    &[],
                    &[],
                );

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nfrom typing import Any, cast\n\n\ndef into_N(v: N | float | str | None) -> N:\n    if (isinstance(v, int) and not isinstance(v, bool)):\n        return N(f=1.0)\n    if isinstance(v, float):\n        return N(f=v)\n    if isinstance(v, str):\n        return N(f=2.0)\n    if isinstance(v, N):\n        return v\n    value4: str | None = cast(Any, v)\n    return N(f=0.0)\n\n\nclass Root:\n    def n(self, v: N | float | str | None) -> N:\n        return into_N(v)\n\n\n__all__ = [\"Root\", \"into_N\"]\n"
                );
            }

            #[test]
            fn module_should_parenthesize_the_lambdas_operators_and_conditionals_it_calls() {
                let list = |t: Ty| Ty::List(Box::new(t));
                let b = Expr::local("b", Ty::Bool);
                let l = Expr::local("l", list(Ty::Int("u64")));
                let x = Expr::local("x", Ty::Int("u64"));
                let intrinsic = |i: Intrinsic, args: Vec<Expr>| {
                    call(Callee::Intrinsic(i), Some(l.clone()), args)
                };
                let closure = |params: &[&str], body: Vec<Expr>| {
                    Expr::new(K::Closure {
                        params: params.iter().map(|p| (*p).to_owned()).collect(),
                        body,
                    })
                };
                let if_ = |cond: Expr, then: Vec<Expr>, els: Option<Vec<Expr>>| {
                    Expr::new(K::If {
                        cond: cond.boxed(),
                        then,
                        els,
                    })
                };
                let sum = Expr::typed(
                    K::Binary {
                        op: "+",
                        l: int(1).boxed(),
                        r: int(2).boxed(),
                    },
                    Ty::Int("u64"),
                );
                let body = vec![
                    intrinsic(Intrinsic::MapOk, vec![closure(&["x"], vec![x.clone()])]),
                    intrinsic(Intrinsic::Any, vec![Expr::local("f", Ty::Fn)]),
                    intrinsic(Intrinsic::All, vec![closure(&["x", "y"], vec![x.clone()])]),
                    intrinsic(
                        Intrinsic::IterForEach,
                        vec![closure(&["x"], vec![x.clone()])],
                    ),
                    intrinsic(
                        Intrinsic::Map,
                        vec![closure(
                            &["x"],
                            vec![call(
                                Callee::Intrinsic(Intrinsic::Assert),
                                None,
                                vec![b.clone()],
                            )],
                        )],
                    ),
                    sum.field("real", Ty::Int("u64")),
                    call(
                        Callee::Extern("ext".into()),
                        None,
                        vec![if_(b.clone(), vec![int(1)], Some(vec![int(2)]))],
                    ),
                    closure(
                        &[],
                        vec![call(
                            Callee::Intrinsic(Intrinsic::Assert),
                            None,
                            vec![b.clone()],
                        )],
                    ),
                    if_(
                        b.clone(),
                        vec![int(3)],
                        Some(vec![if_(
                            Expr::new(K::Lit(Lit::Bool(true))),
                            vec![int(4)],
                            None,
                        )]),
                    ),
                ];
                let f = Func::new(
                    "f",
                    vec![
                        ("b".into(), Ty::Bool),
                        ("l".into(), l.ty.clone()),
                        ("f".into(), Ty::Fn),
                    ],
                    Ty::Unit,
                    body,
                );
                let m = Module {
                    root: "Root".into(),
                    builders: vec!["Root".into()],
                    classes: [class("Root", Vec::new(), vec![f])].into_iter().collect(),
                    ..Module::default()
                };

                let py = Emitter::new(&m, &config()).module();

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nfrom collections.abc import Callable\nfrom typing import Any\n\n\nclass Root:\n    @staticmethod\n    def f(b: bool, l: list[int], f: Callable[..., Any]) -> None:\n        (lambda x: x)(l)\n        any(map(f, l))\n        all(map(lambda x, y: x, l))\n        for x in l:\n            x\n        def _closure0(x: Any) -> Any:\n            assert b\n        list(map(_closure0, l))\n        (1 + 2).real\n        ext(1 if b else 2)\n        def _closure1() -> Any:\n            assert b\n        _closure1\n        if b:\n            3\n        else:\n            4\n\n\n__all__ = [\"Root\"]\n"
                );
            }

            #[test]
            fn module_should_emit_the_one_tuples_empty_tuple_types_and_list_comprehensions() {
                let l = Expr::local("l", Ty::List(Box::new(Ty::Int("u64"))));
                let x = Expr::local("x", Ty::Int("u64"));
                let body = vec![
                    Expr::new(K::Tuple(vec![int(1)])),
                    call(
                        Callee::Intrinsic(Intrinsic::Map),
                        Some(l.clone()),
                        vec![Expr::new(K::Closure {
                            params: vec!["x".into()],
                            body: vec![Expr::new(K::Binary {
                                op: "+",
                                l: x.boxed(),
                                r: int(1).boxed(),
                            })],
                        })],
                    ),
                    let_(
                        "r",
                        call(
                            Callee::Intrinsic(Intrinsic::IterForEach),
                            Some(l.clone()),
                            vec![Expr::new(K::Closure {
                                params: vec!["x".into()],
                                body: vec![Expr::local("x", Ty::Int("u64"))],
                            })],
                        ),
                    ),
                ];
                let f = Func::new(
                    "f",
                    vec![
                        ("u".into(), Ty::Tuple(Vec::new())),
                        ("l".into(), l.ty.clone()),
                    ],
                    Ty::Unit,
                    body,
                );
                let m = Module {
                    root: "Root".into(),
                    builders: vec!["Root".into()],
                    classes: [class("Root", Vec::new(), vec![f])].into_iter().collect(),
                    ..Module::default()
                };

                let py = Emitter::new(&m, &config()).module();

                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\n\nclass Root:\n    @staticmethod\n    def f(u: tuple[()], l: list[int]) -> None:\n        (1,)\n        [x + 1 for x in l]\n        r = list(l)\n\n\n__all__ = [\"Root\"]\n"
                );
            }
        }
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    mod dunder_all {
        use super::*;

        #[test]
        fn dunder_all_should_list_the_names_as_strings() {
            assert_eq!(
                dunder_all(&names(&["A", "b\""])),
                "__all__ = [\"A\", \"b\\\"\"]\n"
            );
        }
    }

    mod sorted_imports {
        use super::*;

        #[test]
        fn sorted_imports_should_sort_the_constants_classes_and_others_ignoring_the_case() {
            assert_eq!(
                sorted_imports(&names(&[
                    "is_into_x",
                    "dB",
                    "into_X",
                    "R",
                    "Db",
                    "D_Tr",
                    "E",
                    "E_A",
                    "into_X"
                ])),
                ["E_A", "D_Tr", "Db", "E", "R", "dB", "into_X", "is_into_x"]
            );
        }
    }

    mod sorted_names {
        use super::*;

        #[test]
        fn sorted_names_should_sort_the_constants_classes_and_others_by_case() {
            assert_eq!(
                sorted_names(&names(&[
                    "x", "_", "Named", "E", "E_A", "X1", "A2b", "D_Tr", "R", "x", "Db", "P"
                ])),
                [
                    "E_A", "X1", "A2b", "D_Tr", "Db", "E", "Named", "P", "R", "_", "x"
                ]
            );
        }
    }
}
