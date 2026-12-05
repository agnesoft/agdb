//! [`Emitter::types`]: the Python declarations of the serde types.

use super::Emitter;
use super::Python;
use super::py_member;
use super::py_name;
use super::py_string;
use crate::codegen::lowered::*;
use crate::codegen::print;

impl Emitter<'_> {
    /// The declarations of the [wire](Module::wire) types as serde
    /// represents them: a struct is a dataclass of its fields (a newtype or
    /// a transparent struct is its field), a unit-only enum an `enum.Enum`
    /// and another enum an abstract class with a dataclass per variant. Each
    /// encodes its JSON by `to_json` and decodes it by `from_json`.
    pub fn types(mut self) -> Python {
        let m = self.m;

        for (name, wire) in &m.wire {
            self.current = name.clone();

            if self.alias(name).is_some() {
                continue;
            }

            match m.classes.get(name) {
                Some(c) => self.struct_declaration(c, wire),
                None => self.enum_declaration(&m.enums[name], wire),
            }
        }

        self.finish(true)
    }

    fn struct_declaration(&mut self, c: &Class, wire: &Wire) {
        let fields: Vec<(&String, &Ty, &Member)> = c
            .fields
            .iter()
            .filter_map(|(f, ty)| wire.members.get(f).filter(|m| !m.skip).map(|m| (f, ty, m)))
            .collect();

        if wire.transparent {
            self.unsupported("a transparent struct without one field");
            return;
        }

        if fields.iter().any(|(_, _, m)| m.flatten) {
            self.unsupported("a flattened field");
            return;
        }

        fields.iter().for_each(|(_, ty, _)| self.wire_check(ty));
        self.imports.insert("import dataclasses");
        self.exported.push(c.name.clone());
        self.out.push_str("\n\n");

        match wire.shape {
            Shape::Unit => {
                self.line(0, "@dataclasses.dataclass");
                self.line(0, &format!("class {}:", c.name));
                self.docstring(1, wire.doc.as_deref());
                self.line(1, "def to_json(self) -> object:");
                self.line(2, "return None");
                self.out.push('\n');
                self.line(1, "@staticmethod");
                self.line(1, &format!("def from_json(json: object) -> {}:", c.name));
                self.line(2, &format!("return {}()", c.name));
            }
            Shape::Tuple => {
                self.line(0, "@dataclasses.dataclass");
                self.line(0, &format!("class {}:", c.name));
                self.docstring(1, wire.doc.as_deref());
                self.tuple_struct(&c.name, &fields);
            }
            Shape::Named => {
                self.line(0, "@dataclasses.dataclass(kw_only=True)");
                self.line(0, &format!("class {}:", c.name));
                self.docstring(1, wire.doc.as_deref());
                self.named_struct(&c.name, &fields);
            }
        }
    }

    fn tuple_struct(&mut self, name: &str, fields: &[(&String, &Ty, &Member)]) {
        for (f, ty, _) in fields {
            let ty = self.annotation(ty);
            self.line(1, &format!("{}: {ty}", py_member(f)));
        }

        self.out.push('\n');
        let json_value = self.helper("json_value");
        let items: Vec<String> = fields
            .iter()
            .map(|(f, _, _)| format!("{json_value}(self.{})", py_member(f)))
            .collect();
        self.line(1, "def to_json(self) -> object:");
        self.line(2, &format!("return [{}]", items.join(", ")));
        self.out.push('\n');
        let json_at = self.helper("json_at");
        let items: Vec<String> = fields
            .iter()
            .enumerate()
            .map(|(i, (_, ty, _))| self.decode(ty, &format!("{json_at}(a, {i})")))
            .collect();
        let json_array = self.helper("json_array");
        self.line(1, "@staticmethod");
        self.line(1, &format!("def from_json(json: object) -> {name}:"));
        self.line(2, &format!("a = {json_array}(json)"));
        self.line(2, &format!("return {name}({})", items.join(", ")));
    }

    fn named_struct(&mut self, name: &str, fields: &[(&String, &Ty, &Member)]) {
        for (f, ty, m) in fields {
            let default = self.default_value(ty, m);
            let ty = self.annotation(ty);
            self.line(1, &format!("{}: {ty}{default}", py_member(f)));
            self.docstring(1, m.doc.as_deref());
        }

        if !fields.is_empty() {
            self.out.push('\n');
        }

        let skipped: Vec<(&String, &Expr)> = self
            .m
            .skipped_defaults
            .iter()
            .filter(|(s, f, _)| s == name && fields.iter().any(|(x, _, _)| *x == f))
            .map(|(_, f, v)| (f, v))
            .collect();
        self.line(1, "def to_json(self) -> object:");

        if fields.is_empty() {
            self.line(2, "return {}");
        } else {
            let json_value = self.helper("json_value");
            let prefix = if skipped.is_empty() {
                "return"
            } else {
                "json: dict[str, object] ="
            };
            self.line(2, &format!("{prefix} {{"));

            for (f, _, m) in fields {
                self.line(
                    3,
                    &format!(
                        "{}: {json_value}(self.{}),",
                        py_string(&m.name),
                        py_member(f)
                    ),
                );
            }

            self.line(2, "}");

            for (f, value) in &skipped {
                let (_, _, m) = fields.iter().find(|(x, _, _)| x == f).expect("field");
                let test = match &value.k {
                    K::Variant { en, payload, .. } if en == "Option" && payload.is_none() => {
                        format!("self.{} is None", py_member(f))
                    }
                    _ => {
                        let value = self.expr(value);
                        format!("self.{} == {value}", py_member(f))
                    }
                };
                self.line(2, &format!("if {test}:"));
                self.line(3, &format!("del json[{}]", py_string(&m.name)));
            }

            if !skipped.is_empty() {
                self.line(2, "return json");
            }
        }

        self.out.push('\n');
        self.line(1, "@staticmethod");
        self.line(1, &format!("def from_json(json: object) -> {name}:"));

        if fields.is_empty() {
            self.line(2, &format!("return {name}()"));
            return;
        }

        let json_object = self.helper("json_object");
        self.line(2, &format!("a = {json_object}(json)"));
        self.line(2, &format!("return {name}("));

        for (f, ty, m) in fields {
            let key = py_string(&m.name);
            let value = if m.optional && !matches!(ty, Ty::Option(_)) {
                let default = self.m.default_of(ty);
                let default = self.expr(&default);
                let decoded = self.decode(ty, &format!("a[{key}]"));
                format!("({decoded} if {key} in a else {default})")
            } else {
                self.decode(ty, &format!("a.get({key})"))
            };
            self.line(3, &format!("{}={value},", py_member(f)));
        }

        self.line(2, ")");
    }

    /// The default of a field that a value may leave out: a value other
    /// than a literal is made per instance.
    fn default_value(&mut self, ty: &Ty, m: &Member) -> String {
        if matches!(ty, Ty::Option(_)) {
            return " = None".into();
        }

        if !m.optional {
            return String::new();
        }

        let default = self.m.default_of(ty);

        match &default.k {
            K::Lit(lit) => format!(" = {}", Self::lit(lit)),
            K::Array(items) if items.is_empty() => {
                " = dataclasses.field(default_factory=list)".into()
            }
            _ => {
                let value = self.expr(&default);
                format!(" = dataclasses.field(default_factory=lambda: {value})")
            }
        }
    }

    fn enum_declaration(&mut self, e: &Enum, wire: &Wire) {
        let variants: Vec<(&Variant, &Member)> = e
            .variants
            .iter()
            .filter_map(|v| {
                wire.members
                    .get(v.name())
                    .filter(|m| !m.skip)
                    .map(|m| (v, m))
            })
            .collect();

        if variants.is_empty() {
            self.notes.push(format!(
                "{}: an enum without variants is not declared",
                e.name
            ));
            return;
        }

        self.exported.push(e.name.clone());
        self.out.push_str("\n\n");

        if self.is_backed(&e.name) {
            self.backed_enum(&e.name, &variants, wire);
        } else {
            self.variants_class(&e.name, &variants, wire);
        }
    }

    /// A unit-only enum as an `enum.Enum` of the names of the variants.
    fn backed_enum(&mut self, name: &str, variants: &[(&Variant, &Member)], wire: &Wire) {
        self.imports.insert("import enum");
        self.line(0, &format!("class {name}(enum.Enum):"));
        self.docstring(1, wire.doc.as_deref());

        for (v, m) in variants {
            self.line(
                1,
                &format!("{} = {}", py_name(v.name()), py_string(&m.name)),
            );
            self.docstring(1, m.doc.as_deref());
        }

        self.out.push('\n');
        self.line(1, "def to_json(self) -> object:");
        self.line(2, "return self.value");
        self.out.push('\n');
        let json_str = self.helper("json_str");
        self.line(1, "@staticmethod");
        self.line(1, &format!("def from_json(json: object) -> {name}:"));
        self.line(2, &format!("return {name}({json_str}(json))"));
    }

    /// An enum as an abstract class with the factories of the variants and
    /// a dataclass per variant encoding in the tagging of the enum.
    fn variants_class(&mut self, name: &str, variants: &[(&Variant, &Member)], wire: &Wire) {
        self.imports.insert("import abc");
        self.imports.insert("import dataclasses");
        self.line(0, &format!("class {name}(abc.ABC):"));
        self.docstring(1, wire.doc.as_deref());

        for (i, (v, m)) in variants.iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }

            let class = format!("{name}_{}", v.name());
            let params = self.variant_params(v, m);
            let declared: Vec<String> = params
                .iter()
                .map(|(n, t)| format!("{n}: {}", self.annotation(t)))
                .collect();
            let passed: Vec<String> = match v {
                Variant::Struct(..) => params.iter().map(|(n, _)| format!("{n}={n}")).collect(),
                _ => params.iter().map(|(n, _)| n.clone()).collect(),
            };
            self.line(1, "@staticmethod");
            self.line(
                1,
                &format!(
                    "def {}({}) -> {class}:",
                    py_name(v.name()),
                    declared.join(", ")
                ),
            );
            self.docstring(2, m.doc.as_deref());
            self.line(2, &format!("return {class}({})", passed.join(", ")));
        }

        self.out.push('\n');
        self.line(1, "@abc.abstractmethod");
        self.line(1, "def to_json(self) -> object: ...");

        if wire.tagging == Tagging::External {
            let json_variant = self.helper("json_variant");
            self.out.push('\n');
            self.line(1, "@staticmethod");
            self.line(1, &format!("def from_json(json: object) -> {name}:"));
            self.line(2, &format!("tag, value = {json_variant}(json)"));

            for (v, m) in variants {
                let value = self.decode_variant(name, v, m);
                self.line(2, &format!("if tag == {}:", py_string(&m.name)));
                self.line(3, &format!("return {value}"));
            }

            self.line(
                2,
                &format!(
                    "raise ValueError({} + tag)",
                    py_string(&format!("unknown variant of {name}: "))
                ),
            );
        } else {
            self.unsupported("decoding an enum not externally tagged");
        }

        for (v, m) in variants {
            let class = format!("{name}_{}", v.name());
            let params = self.variant_params(v, m);
            let decorator = match v {
                Variant::Struct(..) => "@dataclasses.dataclass(kw_only=True)",
                _ => "@dataclasses.dataclass",
            };
            self.exported.push(class.clone());
            self.out.push_str("\n\n");
            self.line(0, decorator);
            self.line(0, &format!("class {class}({name}):"));

            for (n, ty) in &params {
                let ty = self.annotation(ty);
                self.line(1, &format!("{n}: {ty}"));
            }

            if !params.is_empty() {
                self.out.push('\n');
            }

            let json = self.serialize_variant(v, m, &wire.tagging);
            self.line(1, "def to_json(self) -> object:");
            self.line(2, &format!("return {json}"));
        }
    }

    /// The fields of the class of a variant.
    fn variant_params(&mut self, v: &Variant, m: &Member) -> Vec<(String, Ty)> {
        match v {
            Variant::Unit(_) => Vec::new(),
            Variant::Tuple(_, ty) => {
                self.wire_check(ty);
                vec![("value".into(), ty.clone())]
            }
            Variant::Struct(_, fields) => fields
                .iter()
                .filter(|(f, _)| m.fields.get(f).is_some_and(|m| !m.skip))
                .map(|(f, ty)| {
                    self.wire_check(ty);
                    (py_member(f), ty.clone())
                })
                .collect(),
        }
    }

    /// The items of the JSON object of the fields of a struct variant.
    fn variant_object(&mut self, v: &Variant, m: &Member) -> Vec<String> {
        let Variant::Struct(_, fields) = v else {
            return Vec::new();
        };
        let json_value = self.helper("json_value");
        fields
            .iter()
            .filter_map(|(f, _)| m.fields.get(f).filter(|m| !m.skip).map(|fm| (f, fm)))
            .map(|(f, fm)| {
                format!(
                    "{}: {json_value}(self.{})",
                    py_string(&fm.name),
                    py_member(f)
                )
            })
            .collect()
    }

    fn serialize_variant(&mut self, v: &Variant, m: &Member, tagging: &Tagging) -> String {
        let name = py_string(&m.name);
        let object = format!("{{{}}}", self.variant_object(v, m).join(", "));
        let value = match v {
            Variant::Tuple(..) => format!("{}(self.value)", self.helper("json_value")),
            _ => String::new(),
        };

        match (tagging, v) {
            (Tagging::External, Variant::Unit(_)) => name,
            (Tagging::External, Variant::Tuple(..)) => format!("{{{name}: {value}}}"),
            (Tagging::External, Variant::Struct(..)) => format!("{{{name}: {object}}}"),
            (Tagging::Internal(tag) | Tagging::Adjacent(tag, _), Variant::Unit(_)) => {
                format!("{{{}: {name}}}", py_string(tag))
            }
            (Tagging::Internal(tag), Variant::Struct(..)) => {
                let mut items = vec![format!("{}: {name}", py_string(tag))];
                items.extend(self.variant_object(v, m));
                format!("{{{}}}", items.join(", "))
            }
            (Tagging::Internal(tag), Variant::Tuple(_, Ty::Named(n, _)))
                if self.m.classes.contains_key(n) && self.alias(n).is_none() =>
            {
                let json_object = self.helper("json_object");
                format!(
                    "{{{}: {name}, **{json_object}(self.value.to_json())}}",
                    py_string(tag)
                )
            }
            (Tagging::Internal(_), Variant::Tuple(..)) => {
                self.unsupported("an internally tagged variant of no struct")
            }
            (Tagging::Adjacent(tag, content), _) => {
                let payload = match v {
                    Variant::Tuple(..) => value,
                    _ => object,
                };
                format!(
                    "{{{}: {name}, {}: {payload}}}",
                    py_string(tag),
                    py_string(content)
                )
            }
            (Tagging::Untagged, Variant::Unit(_)) => "None".into(),
            (Tagging::Untagged, Variant::Tuple(..)) => value,
            (Tagging::Untagged, Variant::Struct(..)) => object,
        }
    }

    /// The variant of the externally tagged payload `value`.
    fn decode_variant(&mut self, en: &str, v: &Variant, m: &Member) -> String {
        let class = format!("{en}_{}", v.name());

        match v {
            Variant::Unit(_) => format!("{class}()"),
            Variant::Tuple(_, ty) => format!("{class}({})", self.decode(ty, "value")),
            Variant::Struct(_, fields) => {
                let args: Vec<String> = fields
                    .iter()
                    .filter_map(|(f, ty)| m.fields.get(f).filter(|m| !m.skip).map(|fm| (f, ty, fm)))
                    .map(|(f, ty, fm)| {
                        let value = self.decode(ty, &format!("a.get({})", py_string(&fm.name)));
                        format!("{}={value}", py_member(f))
                    })
                    .collect();
                let json_object = self.helper("json_object");
                format!(
                    "(lambda a: {class}({}))({json_object}(value))",
                    args.join(", ")
                )
            }
        }
    }

    /// The value of the JSON `x` as `ty`.
    pub(crate) fn decode(&mut self, ty: &Ty, x: &str) -> String {
        match ty {
            Ty::Unit => "None".into(),
            Ty::Bool => format!("{}({x})", self.helper("json_bool")),
            Ty::Int(_) => format!("{}({x})", self.helper("json_int")),
            Ty::Float => format!("{}({x})", self.helper("json_float")),
            Ty::Str => format!("{}({x})", self.helper("json_str")),
            Ty::List(inner) => {
                let decoder = self.decoder(inner);
                format!("{}({x}, {decoder})", self.helper("json_list"))
            }
            Ty::Option(inner) => {
                let decoder = self.decoder(inner);
                format!("{}({x}, {decoder})", self.helper("json_option"))
            }
            Ty::Tuple(items) if items.len() == 2 => {
                let first = self.decoder(&items[0]);
                let second = self.decoder(&items[1]);
                format!("{}({x}, {first}, {second})", self.helper("json_pair"))
            }
            Ty::Tuple(items) => {
                let json_at = self.helper("json_at");
                let items: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(i, t)| self.decode(t, &format!("{json_at}(a, {i})")))
                    .collect();
                let items = match items.as_slice() {
                    [one] => format!("{one},"),
                    _ => items.join(", "),
                };
                let json_array = self.helper("json_array");
                format!("(lambda a: ({items}))({json_array}({x}))")
            }
            Ty::Named(name, _) => match self.alias(name) {
                Some(alias) => self.decode(&alias, x),
                None => format!("{name}.from_json({x})"),
            },
            Ty::Ref(inner) => self.decode(inner, x),
            _ => x.into(),
        }
    }

    /// The function decoding a value as `ty`.
    fn decoder(&mut self, ty: &Ty) -> String {
        match ty {
            Ty::Unit => "lambda x: None".into(),
            Ty::Bool => self.helper("json_bool").into(),
            Ty::Int(_) => self.helper("json_int").into(),
            Ty::Float => self.helper("json_float").into(),
            Ty::Str => self.helper("json_str").into(),
            Ty::Named(name, _) => match self.alias(name) {
                Some(alias) => self.decoder(&alias),
                None => format!("{name}.from_json"),
            },
            ty => format!("lambda x: {}", self.decode(ty, "x")),
        }
    }

    /// Reports the named types in `ty` that serde does not serialize.
    fn wire_check(&mut self, ty: &Ty) {
        match ty {
            Ty::Unit | Ty::Bool | Ty::Int(_) | Ty::Float | Ty::Str | Ty::Param(_) => {}
            Ty::List(inner) | Ty::Option(inner) | Ty::Ref(inner) => self.wire_check(inner),
            Ty::Tuple(items) => items.iter().for_each(|t| self.wire_check(t)),
            Ty::Named(name, _) if self.m.wire.contains_key(name) => {}
            ty => {
                self.unsupported(&format!("{} is no serde type", print::ty(ty)));
            }
        }
    }

    /// The docstring of the documentation.
    fn docstring(&mut self, indent: usize, doc: Option<&str>) {
        let Some(doc) = doc.filter(|d| !d.trim().is_empty()) else {
            return;
        };
        let doc = doc.replace('\\', "\\\\").replace("\"\"\"", "\\\"\\\"\\\"");
        let lines: Vec<&str> = doc.lines().collect();

        match lines.as_slice() {
            [line] => self.line(indent, &format!("\"\"\"{line}\"\"\"")),
            _ => {
                self.line(indent, &format!("\"\"\"{}", lines[0]));

                for line in &lines[1..] {
                    if line.is_empty() {
                        self.out.push('\n');
                    } else {
                        self.line(indent, line);
                    }
                }

                self.line(indent, "\"\"\"");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::pass::Passes;
    use crate::codegen::pass::Resolve;
    use crate::codegen::python::PythonConfig;
    use crate::codegen::test_utilities::lower;

    /// The declarations of the wire types `data` and what they reach,
    /// declared after `Root`.
    fn declared(source: &str, data: &[&str]) -> Python {
        let (mut m, errors) = lower(&format!("pub struct Root;\n{source}"), &[], data);
        assert_eq!(errors, Vec::<String>::new());
        Passes::new().with(Resolve).run(&mut m, &mut |_, _| {});
        let config = PythonConfig {
            header: "# header".into(),
            runtime: ".runtime".into(),
            imports: Vec::new(),
        };
        Emitter::new(&m, &config).types()
    }

    mod emitter {
        use super::*;

        mod types {
            use super::*;

            #[test]
            fn types_should_declare_the_structs_as_serde_serializes_them() {
                let py = declared(
                    r#"/// A
///
/// */ b
#[derive(Serialize)]
pub struct Named<T> {
    /// a
    pub a: u8,
    pub b: Option<String>,
    #[serde(default)]
    pub c: Vec<Option<bool>>,
    #[serde(skip)]
    pub d: u8,
    #[serde(rename = "e'f")]
    pub e: (u8, f64),
    pub g: T,
    pub h: Unit,
    pub i: (),
    pub j: Vec<Newtype>,
    #[serde(default)]
    pub k: E,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub l: Option<u8>,
    #[serde(skip_serializing_if = "E::is_a")]
    pub m: E,
    pub n: Vec<bool>,
    pub o: Vec<f64>,
    pub p: Vec<String>,
    pub q: Vec<u8>,
    pub r: Vec<Unit>,
    pub s: Newtype,
    #[serde(default)]
    pub t: P,
    pub u: bool,
    pub v: &'static str,
}
#[derive(Serialize)]
pub struct Unit;
#[derive(Serialize)]
pub struct Newtype(pub u8);
#[derive(Serialize)]
pub struct Tuple(pub u8, pub Named<u8>);
#[derive(Serialize)]
pub struct Skipped(pub u8, #[serde(skip)] pub u8);
#[derive(Serialize)]
#[serde(transparent)]
pub struct Transparent { pub a: Newtype }
#[derive(Serialize)]
pub struct Nothing {}
#[derive(Serialize, Default)]
pub enum E { #[default] A, B(u8) }
impl E {
    pub fn is_a(&self) -> bool {
        matches!(self, E::A)
    }
}
#[derive(Serialize)]
pub enum P { A, B(E) }
impl Default for P {
    fn default() -> Self {
        P::B(E::B(1))
    }
}"#,
                    &["Named", "Skipped", "Transparent", "Nothing"],
                );

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport abc\nimport dataclasses\nfrom typing import Any\n\nfrom .runtime import json_array, json_at, json_bool, json_float, json_int, json_list, json_object, json_option, json_pair, json_str, json_value, json_variant\n\n\nclass E(abc.ABC):\n    @staticmethod\n    def A() -> E_A:\n        return E_A()\n\n    @staticmethod\n    def B(value: int) -> E_B:\n        return E_B(value)\n\n    @abc.abstractmethod\n    def to_json(self) -> object: ...\n\n    @staticmethod\n    def from_json(json: object) -> E:\n        tag, value = json_variant(json)\n        if tag == \"A\":\n            return E_A()\n        if tag == \"B\":\n            return E_B(json_int(value))\n        raise ValueError(\"unknown variant of E: \" + tag)\n\n\n@dataclasses.dataclass\nclass E_A(E):\n    def to_json(self) -> object:\n        return \"A\"\n\n\n@dataclasses.dataclass\nclass E_B(E):\n    value: int\n\n    def to_json(self) -> object:\n        return {\"B\": json_value(self.value)}\n\n\n@dataclasses.dataclass(kw_only=True)\nclass Named:\n    \"\"\"A\n\n    */ b\n    \"\"\"\n    a: int\n    \"\"\"a\"\"\"\n    b: str | None = None\n    c: list[bool | None] = dataclasses.field(default_factory=list)\n    e: tuple[int, float]\n    g: Any\n    h: Unit\n    i: None\n    j: list[int]\n    k: E = dataclasses.field(default_factory=lambda: E.A())\n    l: int | None = None\n    m: E = dataclasses.field(default_factory=lambda: E.A())\n    n: list[bool]\n    o: list[float]\n    p: list[str]\n    q: list[int]\n    r: list[Unit]\n    s: int\n    t: P = dataclasses.field(default_factory=lambda: P.B(E.B(1)))\n    u: bool\n    v: str\n\n    def to_json(self) -> object:\n        json: dict[str, object] = {\n            \"a\": json_value(self.a),\n            \"b\": json_value(self.b),\n            \"c\": json_value(self.c),\n            \"e'f\": json_value(self.e),\n            \"g\": json_value(self.g),\n            \"h\": json_value(self.h),\n            \"i\": json_value(self.i),\n            \"j\": json_value(self.j),\n            \"k\": json_value(self.k),\n            \"l\": json_value(self.l),\n            \"m\": json_value(self.m),\n            \"n\": json_value(self.n),\n            \"o\": json_value(self.o),\n            \"p\": json_value(self.p),\n            \"q\": json_value(self.q),\n            \"r\": json_value(self.r),\n            \"s\": json_value(self.s),\n            \"t\": json_value(self.t),\n            \"u\": json_value(self.u),\n            \"v\": json_value(self.v),\n        }\n        if self.l is None:\n            del json[\"l\"]\n        if self.m == E.A():\n            del json[\"m\"]\n        return json\n\n    @staticmethod\n    def from_json(json: object) -> Named:\n        a = json_object(json)\n        return Named(\n            a=json_int(a.get(\"a\")),\n            b=json_option(a.get(\"b\"), json_str),\n            c=(json_list(a[\"c\"], lambda x: json_option(x, json_bool)) if \"c\" in a else []),\n            e=json_pair(a.get(\"e'f\"), json_int, json_float),\n            g=a.get(\"g\"),\n            h=Unit.from_json(a.get(\"h\")),\n            i=None,\n            j=json_list(a.get(\"j\"), json_int),\n            k=(E.from_json(a[\"k\"]) if \"k\" in a else E.A()),\n            l=json_option(a.get(\"l\"), json_int),\n            m=(E.from_json(a[\"m\"]) if \"m\" in a else E.A()),\n            n=json_list(a.get(\"n\"), json_bool),\n            o=json_list(a.get(\"o\"), json_float),\n            p=json_list(a.get(\"p\"), json_str),\n            q=json_list(a.get(\"q\"), json_int),\n            r=json_list(a.get(\"r\"), Unit.from_json),\n            s=json_int(a.get(\"s\")),\n            t=(P.from_json(a[\"t\"]) if \"t\" in a else P.B(E.B(1))),\n            u=json_bool(a.get(\"u\")),\n            v=json_str(a.get(\"v\")),\n        )\n\n\n@dataclasses.dataclass(kw_only=True)\nclass Nothing:\n    def to_json(self) -> object:\n        return {}\n\n    @staticmethod\n    def from_json(json: object) -> Nothing:\n        return Nothing()\n\n\nclass P(abc.ABC):\n    @staticmethod\n    def A() -> P_A:\n        return P_A()\n\n    @staticmethod\n    def B(value: E) -> P_B:\n        return P_B(value)\n\n    @abc.abstractmethod\n    def to_json(self) -> object: ...\n\n    @staticmethod\n    def from_json(json: object) -> P:\n        tag, value = json_variant(json)\n        if tag == \"A\":\n            return P_A()\n        if tag == \"B\":\n            return P_B(E.from_json(value))\n        raise ValueError(\"unknown variant of P: \" + tag)\n\n\n@dataclasses.dataclass\nclass P_A(P):\n    def to_json(self) -> object:\n        return \"A\"\n\n\n@dataclasses.dataclass\nclass P_B(P):\n    value: E\n\n    def to_json(self) -> object:\n        return {\"B\": json_value(self.value)}\n\n\n@dataclasses.dataclass\nclass Skipped:\n    _0: int\n\n    def to_json(self) -> object:\n        return [json_value(self._0)]\n\n    @staticmethod\n    def from_json(json: object) -> Skipped:\n        a = json_array(json)\n        return Skipped(json_int(json_at(a, 0)))\n\n\n@dataclasses.dataclass\nclass Unit:\n    def to_json(self) -> object:\n        return None\n\n    @staticmethod\n    def from_json(json: object) -> Unit:\n        return Unit()\n\n\n__all__ = [\"E_A\", \"E_B\", \"P_A\", \"P_B\", \"E\", \"Named\", \"Nothing\", \"P\", \"Skipped\", \"Unit\"]\n"
                );
            }

            #[test]
            fn types_should_declare_the_enums_in_their_tagging() {
                let py = declared(
                    r#"/// E
#[derive(Serialize)]
pub enum External {
    /// a
    A,
    B(u8),
    C(u8, String),
    D { a: u8, #[serde(skip)] b: u8, #[serde(rename = "x")] c: Option<u8> },
    #[serde(skip)]
    E,
}
#[derive(Serialize)]
#[serde(tag = "t")]
pub enum Internal { A, B { a: u8 }, C(Inner) }
#[derive(Serialize)]
#[serde(tag = "t", content = "c")]
pub enum Adjacent { A, B(u8), C { a: u8 } }
#[derive(Serialize)]
#[serde(untagged)]
pub enum Untagged { A, B(u8), C { a: u8 } }
#[derive(Serialize)]
pub enum Empty {}
#[derive(Serialize)]
pub enum Skipped { #[serde(skip)] A }
/// K
#[derive(Serialize)]
pub enum Backed {
    /// a
    A,
    #[serde(rename = "b'")]
    B,
}
#[derive(Serialize)]
pub struct Inner { pub b: u8 }"#,
                    &[
                        "External", "Internal", "Adjacent", "Untagged", "Empty", "Skipped",
                        "Backed",
                    ],
                );

                assert_eq!(
                    py.unsupported,
                    [
                        "Adjacent: `decoding an enum not externally tagged`",
                        "Internal: `decoding an enum not externally tagged`",
                        "Untagged: `decoding an enum not externally tagged`"
                    ]
                );
                assert_eq!(
                    py.notes,
                    [
                        "Empty: an enum without variants is not declared",
                        "Skipped: an enum without variants is not declared"
                    ]
                );
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport abc\nimport dataclasses\nimport enum\n\nfrom .runtime import json_int, json_object, json_option, json_pair, json_str, json_value, json_variant\n\n\nclass Adjacent(abc.ABC):\n    @staticmethod\n    def A() -> Adjacent_A:\n        return Adjacent_A()\n\n    @staticmethod\n    def B(value: int) -> Adjacent_B:\n        return Adjacent_B(value)\n\n    @staticmethod\n    def C(a: int) -> Adjacent_C:\n        return Adjacent_C(a=a)\n\n    @abc.abstractmethod\n    def to_json(self) -> object: ...\n\n\n@dataclasses.dataclass\nclass Adjacent_A(Adjacent):\n    def to_json(self) -> object:\n        return {\"t\": \"A\"}\n\n\n@dataclasses.dataclass\nclass Adjacent_B(Adjacent):\n    value: int\n\n    def to_json(self) -> object:\n        return {\"t\": \"B\", \"c\": json_value(self.value)}\n\n\n@dataclasses.dataclass(kw_only=True)\nclass Adjacent_C(Adjacent):\n    a: int\n\n    def to_json(self) -> object:\n        return {\"t\": \"C\", \"c\": {\"a\": json_value(self.a)}}\n\n\nclass Backed(enum.Enum):\n    \"\"\"K\"\"\"\n    A = \"A\"\n    \"\"\"a\"\"\"\n    B = \"b'\"\n\n    def to_json(self) -> object:\n        return self.value\n\n    @staticmethod\n    def from_json(json: object) -> Backed:\n        return Backed(json_str(json))\n\n\nclass External(abc.ABC):\n    \"\"\"E\"\"\"\n    @staticmethod\n    def A() -> External_A:\n        \"\"\"a\"\"\"\n        return External_A()\n\n    @staticmethod\n    def B(value: int) -> External_B:\n        return External_B(value)\n\n    @staticmethod\n    def C(value: tuple[int, str]) -> External_C:\n        return External_C(value)\n\n    @staticmethod\n    def D(a: int, c: int | None) -> External_D:\n        return External_D(a=a, c=c)\n\n    @abc.abstractmethod\n    def to_json(self) -> object: ...\n\n    @staticmethod\n    def from_json(json: object) -> External:\n        tag, value = json_variant(json)\n        if tag == \"A\":\n            return External_A()\n        if tag == \"B\":\n            return External_B(json_int(value))\n        if tag == \"C\":\n            return External_C(json_pair(value, json_int, json_str))\n        if tag == \"D\":\n            return (lambda a: External_D(a=json_int(a.get(\"a\")), c=json_option(a.get(\"x\"), json_int)))(json_object(value))\n        raise ValueError(\"unknown variant of External: \" + tag)\n\n\n@dataclasses.dataclass\nclass External_A(External):\n    def to_json(self) -> object:\n        return \"A\"\n\n\n@dataclasses.dataclass\nclass External_B(External):\n    value: int\n\n    def to_json(self) -> object:\n        return {\"B\": json_value(self.value)}\n\n\n@dataclasses.dataclass\nclass External_C(External):\n    value: tuple[int, str]\n\n    def to_json(self) -> object:\n        return {\"C\": json_value(self.value)}\n\n\n@dataclasses.dataclass(kw_only=True)\nclass External_D(External):\n    a: int\n    c: int | None\n\n    def to_json(self) -> object:\n        return {\"D\": {\"a\": json_value(self.a), \"x\": json_value(self.c)}}\n\n\n@dataclasses.dataclass(kw_only=True)\nclass Inner:\n    b: int\n\n    def to_json(self) -> object:\n        return {\n            \"b\": json_value(self.b),\n        }\n\n    @staticmethod\n    def from_json(json: object) -> Inner:\n        a = json_object(json)\n        return Inner(\n            b=json_int(a.get(\"b\")),\n        )\n\n\nclass Internal(abc.ABC):\n    @staticmethod\n    def A() -> Internal_A:\n        return Internal_A()\n\n    @staticmethod\n    def B(a: int) -> Internal_B:\n        return Internal_B(a=a)\n\n    @staticmethod\n    def C(value: Inner) -> Internal_C:\n        return Internal_C(value)\n\n    @abc.abstractmethod\n    def to_json(self) -> object: ...\n\n\n@dataclasses.dataclass\nclass Internal_A(Internal):\n    def to_json(self) -> object:\n        return {\"t\": \"A\"}\n\n\n@dataclasses.dataclass(kw_only=True)\nclass Internal_B(Internal):\n    a: int\n\n    def to_json(self) -> object:\n        return {\"t\": \"B\", \"a\": json_value(self.a)}\n\n\n@dataclasses.dataclass\nclass Internal_C(Internal):\n    value: Inner\n\n    def to_json(self) -> object:\n        return {\"t\": \"C\", **json_object(self.value.to_json())}\n\n\nclass Untagged(abc.ABC):\n    @staticmethod\n    def A() -> Untagged_A:\n        return Untagged_A()\n\n    @staticmethod\n    def B(value: int) -> Untagged_B:\n        return Untagged_B(value)\n\n    @staticmethod\n    def C(a: int) -> Untagged_C:\n        return Untagged_C(a=a)\n\n    @abc.abstractmethod\n    def to_json(self) -> object: ...\n\n\n@dataclasses.dataclass\nclass Untagged_A(Untagged):\n    def to_json(self) -> object:\n        return None\n\n\n@dataclasses.dataclass\nclass Untagged_B(Untagged):\n    value: int\n\n    def to_json(self) -> object:\n        return json_value(self.value)\n\n\n@dataclasses.dataclass(kw_only=True)\nclass Untagged_C(Untagged):\n    a: int\n\n    def to_json(self) -> object:\n        return {\"a\": json_value(self.a)}\n\n\n__all__ = [\"Adjacent\", \"Adjacent_A\", \"Adjacent_B\", \"Adjacent_C\", \"Backed\", \"External\", \"External_A\", \"External_B\", \"External_C\", \"External_D\", \"Inner\", \"Internal\", \"Internal_A\", \"Internal_B\", \"Internal_C\", \"Untagged\", \"Untagged_A\", \"Untagged_B\", \"Untagged_C\"]\n"
                );
            }

            #[test]
            fn types_should_report_the_types_serde_does_not_serialize() {
                let py = declared(
                    r#"#[derive(Serialize)]
#[serde(transparent)]
pub struct Two { pub a: u8, pub b: u8 }
#[derive(Serialize)]
#[serde(tag = "t")]
pub enum Tagged { A(u8), B(Newtype) }
#[derive(Serialize)]
pub struct Uses { pub a: Plain }
#[derive(Serialize)]
pub struct Flattened { pub a: u8, #[serde(flatten)] pub b: Uses }
#[derive(Serialize)]
pub struct Newtype(pub u8);
pub struct Plain { pub a: u8 }"#,
                    &["Two", "Tagged", "Uses", "Flattened"],
                );

                assert_eq!(
                    py.unsupported,
                    [
                        "Flattened: `a flattened field`",
                        "Tagged: `decoding an enum not externally tagged`",
                        "Tagged: `an internally tagged variant of no struct`",
                        "Tagged: `an internally tagged variant of no struct`",
                        "Two: `a transparent struct without one field`",
                        "Uses: `Plain is no serde type`"
                    ]
                );
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport abc\nimport dataclasses\n\nfrom .runtime import json_object, json_value\n\n\nclass Tagged(abc.ABC):\n    @staticmethod\n    def A(value: int) -> Tagged_A:\n        return Tagged_A(value)\n\n    @staticmethod\n    def B(value: int) -> Tagged_B:\n        return Tagged_B(value)\n\n    @abc.abstractmethod\n    def to_json(self) -> object: ...\n\n\n@dataclasses.dataclass\nclass Tagged_A(Tagged):\n    value: int\n\n    def to_json(self) -> object:\n        return unsupported()\n\n\n@dataclasses.dataclass\nclass Tagged_B(Tagged):\n    value: int\n\n    def to_json(self) -> object:\n        return unsupported()\n\n\n@dataclasses.dataclass(kw_only=True)\nclass Uses:\n    a: Plain\n\n    def to_json(self) -> object:\n        return {\n            \"a\": json_value(self.a),\n        }\n\n    @staticmethod\n    def from_json(json: object) -> Uses:\n        a = json_object(json)\n        return Uses(\n            a=Plain.from_json(a.get(\"a\")),\n        )\n\n\n__all__ = [\"Tagged\", \"Tagged_A\", \"Tagged_B\", \"Uses\"]\n"
                );
            }

            #[test]
            fn types_should_decode_the_literal_defaults_floats_and_tuples() {
                let py = declared(
                    r#"#[derive(Serialize)]
pub struct S {
    #[serde(default)]
    pub w: u8,
    pub x: f64,
    pub y: (u8,),
    pub z: (u8, String, bool),
}"#,
                    &["S"],
                );

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport dataclasses\n\nfrom .runtime import json_array, json_at, json_bool, json_float, json_int, json_object, json_str, json_value\n\n\n@dataclasses.dataclass(kw_only=True)\nclass S:\n    w: int = 0\n    x: float\n    y: tuple[int]\n    z: tuple[int, str, bool]\n\n    def to_json(self) -> object:\n        return {\n            \"w\": json_value(self.w),\n            \"x\": json_value(self.x),\n            \"y\": json_value(self.y),\n            \"z\": json_value(self.z),\n        }\n\n    @staticmethod\n    def from_json(json: object) -> S:\n        a = json_object(json)\n        return S(\n            w=(json_int(a[\"w\"]) if \"w\" in a else 0),\n            x=json_float(a.get(\"x\")),\n            y=(lambda a: (json_int(json_at(a, 0)),))(json_array(a.get(\"y\"))),\n            z=(lambda a: (json_int(json_at(a, 0)), json_str(json_at(a, 1)), json_bool(json_at(a, 2))))(json_array(a.get(\"z\"))),\n        )\n\n\n__all__ = [\"S\"]\n"
                );
            }
        }
    }
}
