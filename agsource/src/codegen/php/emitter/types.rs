//! [`Emitter::types`]: the PHP declarations of the serde types.

use super::Emitter;
use super::Php;
use super::escape_php;
use super::php_member;
use crate::codegen::lowered::*;
use crate::codegen::print;

/// The decoders of the values of `json_decode($json, true)`, throwing on a
/// value of another type.
const JSON: &str = "/** @return array<mixed> */
function json_array(mixed $json): array
{
    if (!is_array($json)) {
        throw new \\UnexpectedValueException('expected an array or an object, got ' . get_debug_type($json));
    }

    return $json;
}

function json_bool(mixed $json): bool
{
    if (!is_bool($json)) {
        throw new \\UnexpectedValueException('expected a bool, got ' . get_debug_type($json));
    }

    return $json;
}

function json_int(mixed $json): int
{
    if (!is_int($json)) {
        throw new \\UnexpectedValueException('expected an int, got ' . get_debug_type($json));
    }

    return $json;
}

function json_float(mixed $json): float
{
    if (is_int($json)) {
        return (float) $json;
    }

    if (!is_float($json)) {
        throw new \\UnexpectedValueException('expected a float, got ' . get_debug_type($json));
    }

    return $json;
}

function json_string(mixed $json): string
{
    if (!is_string($json)) {
        throw new \\UnexpectedValueException('expected a string, got ' . get_debug_type($json));
    }

    return $json;
}

/**
 * @template T
 * @param callable(mixed): T $decode
 * @return array<T>
 */
function json_list(mixed $json, callable $decode): array
{
    return array_map($decode, json_array($json));
}

/**
 * @template T
 * @param callable(mixed): T $decode
 * @return T|null
 */
function json_option(mixed $json, callable $decode): mixed
{
    return $json === null ? null : $decode($json);
}

/**
 * The name and the payload of an externally tagged variant.
 *
 * @return array{string, mixed}
 */
function json_variant(mixed $json): array
{
    if (is_string($json)) {
        return [$json, null];
    }

    if (is_array($json) && count($json) === 1) {
        $tag = array_key_first($json);

        if (is_string($tag)) {
            return [$tag, $json[$tag]];
        }
    }

    throw new \\UnexpectedValueException('expected a variant, got ' . get_debug_type($json));
}
";

impl Emitter<'_> {
    /// The declarations of the [wire](Module::wire) types as serde
    /// represents them: a struct is a class of its fields (a newtype or a
    /// transparent struct is its field), a unit-only enum a backed enum and
    /// another enum an abstract class with a final class per variant. Each
    /// serializes by `\JsonSerializable` and decodes by `fromJson` the value
    /// of `json_decode($json, true)`.
    pub fn types(mut self) -> Php {
        let m = self.m;
        self.out.push_str(JSON);
        self.out.push('\n');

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

        Php {
            code: self.php_header() + &self.out,
            notes: self.notes,
            unsupported: self.unsupported,
        }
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
        self.php_doc(0, wire.doc.as_deref(), &[]);
        self.line(
            0,
            &format!("class {} implements \\JsonSerializable {{", c.name),
        );

        match wire.shape {
            Shape::Unit => {
                self.line(1, "public function jsonSerialize(): mixed {");
                self.line(2, "return null;");
                self.line(1, "}\n");
                self.line(1, "public static function fromJson(mixed $json): self {");
                self.line(2, "return new self();");
                self.line(1, "}");
            }
            Shape::Tuple => self.tuple_struct(&fields),
            Shape::Named => self.named_struct(&c.name, &fields),
        }

        self.line(0, "}\n");
    }

    fn tuple_struct(&mut self, fields: &[(&String, &Ty, &Member)]) {
        let params: Vec<(String, Ty)> = fields
            .iter()
            .map(|(f, ty, _)| ((*f).clone(), (*ty).clone()))
            .collect();
        self.constructor(&params, "");
        self.line(0, "");
        let items: Vec<String> = params
            .iter()
            .map(|(f, _)| format!("$this->{}", php_member(f)))
            .collect();
        self.line(1, "public function jsonSerialize(): mixed {");
        self.line(2, &format!("return [{}];", items.join(", ")));
        self.line(1, "}\n");
        let items: Vec<String> = params
            .iter()
            .enumerate()
            .map(|(i, (_, ty))| self.decode(ty, &format!("$a[{i}] ?? null")))
            .collect();
        self.line(1, "public static function fromJson(mixed $json): self {");
        self.line(2, "$a = json_array($json);");
        self.line(2, &format!("return new self({});", items.join(", ")));
        self.line(1, "}");
    }

    fn named_struct(&mut self, name: &str, fields: &[(&String, &Ty, &Member)]) {
        // WHY: PHP requires the parameters with a default last.
        let (required, defaulted): (Vec<_>, Vec<_>) = fields
            .iter()
            .partition(|(_, ty, m)| !m.optional && !matches!(ty, Ty::Option(_)));
        let ordered: Vec<&(&String, &Ty, &Member)> =
            required.into_iter().chain(defaulted).collect();

        if !ordered.is_empty() {
            let params: Vec<(String, Ty)> = ordered
                .iter()
                .map(|(f, ty, _)| (php_member(f), (*ty).clone()))
                .collect();
            self.docblock(1, &params, None);
            self.line(1, "public function __construct(");

            for (f, ty, m) in &ordered {
                self.php_doc(2, m.doc.as_deref(), &[]);
                let default = self.default_value(ty, m);
                let ty = self.param_ty(ty);
                self.line(2, &format!("public {ty} ${}{default},", php_member(f)));
            }

            self.line(1, ") {}\n");
        }

        self.line(1, "public function jsonSerialize(): mixed {");
        let skipped: Vec<(&String, &Expr)> = self
            .m
            .skipped_defaults
            .iter()
            .filter(|(s, f, _)| s == name && fields.iter().any(|(x, _, _)| *x == f))
            .map(|(_, f, v)| (f, v))
            .collect();

        if fields.is_empty() {
            self.line(2, "return new \\stdClass();");
        } else {
            let prefix = if skipped.is_empty() {
                "return"
            } else {
                "$json ="
            };
            self.line(2, &format!("{prefix} ["));

            for (f, _, m) in fields {
                self.line(
                    3,
                    &format!("'{}' => $this->{},", escape_php(&m.name), php_member(f)),
                );
            }

            self.line(2, "];");

            for (f, value) in &skipped {
                let (_, ty, m) = fields.iter().find(|(x, _, _)| x == f).expect("field");
                let op = if self.is_object(ty) { "==" } else { "===" };
                let value = self.constant(value);
                self.line(2, &format!("if ($this->{} {op} {value}) {{", php_member(f)));
                self.line(3, &format!("unset($json['{}']);", escape_php(&m.name)));
                self.line(2, "}");
            }

            if !skipped.is_empty() {
                self.line(2, "return $json;");
            }
        }

        self.line(1, "}\n");
        self.line(1, "public static function fromJson(mixed $json): self {");

        if fields.is_empty() {
            self.line(2, "return new self();");
        } else {
            self.line(2, "$a = json_array($json);");
            self.line(2, "return new self(");

            for (f, ty, m) in fields {
                let key = escape_php(&m.name);
                let value = if m.optional && !matches!(ty, Ty::Option(_)) {
                    let default = self.m.default_of(ty);
                    let default = self.constant(&default);
                    let decoded = self.decode(ty, &format!("$a['{key}']"));
                    format!("array_key_exists('{key}', $a) ? {decoded} : {default}")
                } else {
                    self.decode(ty, &format!("$a['{key}'] ?? null"))
                };
                self.line(3, &format!("{}: {value},", php_member(f)));
            }

            self.line(2, ");");
        }

        self.line(1, "}");
    }

    /// The default of a parameter that a value may leave out.
    fn default_value(&mut self, ty: &Ty, m: &Member) -> String {
        if matches!(ty, Ty::Option(_)) {
            " = null".into()
        } else if m.optional {
            let default = self.m.default_of(ty);
            format!(" = {}", self.constant(&default))
        } else {
            String::new()
        }
    }

    /// The value as a PHP constant expression: a variant of a payload enum
    /// is the `new` of its class.
    fn constant(&mut self, e: &Expr) -> String {
        match &e.k {
            K::Variant { en, var, payload } if en != "Option" && !self.is_backed(en) => {
                let payload = payload
                    .as_deref()
                    .map(|p| self.constant(p))
                    .unwrap_or_default();
                format!("new {en}_{var}({payload})")
            }
            _ => self.expr(e),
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

        if self.is_backed(&e.name) {
            self.php_doc(0, wire.doc.as_deref(), &[]);
            self.backed_enum(&e.name, &variants);
        } else {
            let sealed: Vec<String> = variants
                .iter()
                .map(|(v, _)| format!("{}_{}", e.name, v.name()))
                .collect();
            let sealed = format!("@phpstan-sealed {}", sealed.join("|"));
            self.php_doc(0, wire.doc.as_deref(), &[sealed]);
            self.variants_class(&e.name, &variants, wire);
        }
    }

    /// A unit-only enum as a backed enum of the names of the variants.
    fn backed_enum(&mut self, name: &str, variants: &[(&Variant, &Member)]) {
        self.line(0, &format!("enum {name}: string {{"));

        for (v, m) in variants {
            self.php_doc(1, m.doc.as_deref(), &[]);
            self.line(
                1,
                &format!("case {} = '{}';", v.name(), escape_php(&m.name)),
            );
        }

        self.line(0, "");
        self.line(1, "public static function fromJson(mixed $json): self {");
        self.line(2, "return self::from(json_string($json));");
        self.line(1, "}");
        self.line(0, "}\n");
    }

    /// An enum as an abstract class with the factories of the variants and
    /// a final class per variant serializing in the tagging of the enum.
    fn variants_class(&mut self, name: &str, variants: &[(&Variant, &Member)], wire: &Wire) {
        self.line(
            0,
            &format!("abstract class {name} implements \\JsonSerializable {{"),
        );

        for (i, (v, m)) in variants.iter().enumerate() {
            if i > 0 {
                self.line(0, "");
            }

            let class = format!("{name}_{}", v.name());
            let params = self.variant_params(v, m);
            self.php_doc(1, m.doc.as_deref(), &[]);
            self.docblock(1, &params, None);
            let declared: Vec<String> = params
                .iter()
                .map(|(n, t)| format!("{} ${n}", self.param_ty(t)))
                .collect();
            let passed: Vec<String> = params.iter().map(|(n, _)| format!("${n}")).collect();
            self.line(
                1,
                &format!(
                    "public static function {}({}): {class} {{",
                    v.name(),
                    declared.join(", ")
                ),
            );
            self.line(2, &format!("return new {class}({});", passed.join(", ")));
            self.line(1, "}");
        }

        if wire.tagging == Tagging::External {
            self.line(0, "");
            self.line(1, "public static function fromJson(mixed $json): self {");
            self.line(2, "[$tag, $value] = json_variant($json);\n");
            self.line(2, "return match ($tag) {");

            for (v, m) in variants {
                let value = self.decode_variant(name, v, m);
                self.line(3, &format!("'{}' => {value},", escape_php(&m.name)));
            }

            self.line(
                3,
                &format!(
                    "default => throw new \\UnexpectedValueException('unknown variant of {name}: ' . $tag),"
                ),
            );
            self.line(2, "};");
            self.line(1, "}");
        } else {
            self.unsupported("decoding an enum not externally tagged");
        }

        self.line(0, "}\n");

        for (v, m) in variants {
            let class = format!("{name}_{}", v.name());
            let params = self.variant_params(v, m);
            self.line(0, &format!("final class {class} extends {name} {{"));

            if !params.is_empty() {
                self.constructor(&params, "");
                self.line(0, "");
            }

            let json = self.serialize_variant(v, m, &wire.tagging);
            self.line(1, "public function jsonSerialize(): mixed {");
            self.line(2, &format!("return {json};"));
            self.line(1, "}");
            self.line(0, "}\n");
        }
    }

    /// The properties of the class of a variant.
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
                    (php_member(f), ty.clone())
                })
                .collect(),
        }
    }

    /// The object of the fields of a struct variant.
    fn variant_object(&self, v: &Variant, m: &Member) -> Vec<String> {
        let Variant::Struct(_, fields) = v else {
            return Vec::new();
        };
        fields
            .iter()
            .filter_map(|(f, _)| m.fields.get(f).filter(|m| !m.skip).map(|fm| (f, fm)))
            .map(|(f, fm)| format!("'{}' => $this->{}", escape_php(&fm.name), php_member(f)))
            .collect()
    }

    fn serialize_variant(&mut self, v: &Variant, m: &Member, tagging: &Tagging) -> String {
        let name = format!("'{}'", escape_php(&m.name));
        let object = self.variant_object(v, m);
        let object = if object.is_empty() {
            "new \\stdClass()".to_owned()
        } else {
            format!("[{}]", object.join(", "))
        };

        match (tagging, v) {
            (Tagging::External, Variant::Unit(_)) => name,
            (Tagging::External, Variant::Tuple(..)) => format!("[{name} => $this->value]"),
            (Tagging::External, Variant::Struct(..)) => format!("[{name} => {object}]"),
            (Tagging::Internal(tag) | Tagging::Adjacent(tag, _), Variant::Unit(_)) => {
                format!("['{}' => {name}]", escape_php(tag))
            }
            (Tagging::Internal(tag), Variant::Struct(..)) => {
                let mut items = vec![format!("'{}' => {name}", escape_php(tag))];
                items.extend(self.variant_object(v, m));
                format!("[{}]", items.join(", "))
            }
            (Tagging::Internal(tag), Variant::Tuple(_, Ty::Named(n, _)))
                if self.m.classes.contains_key(n) && self.alias(n).is_none() =>
            {
                format!(
                    "array_merge(['{}' => {name}], json_array($this->value->jsonSerialize()))",
                    escape_php(tag)
                )
            }
            (Tagging::Internal(_), Variant::Tuple(..)) => {
                self.unsupported("an internally tagged variant of no struct")
            }
            (Tagging::Adjacent(tag, content), _) => {
                let payload = match v {
                    Variant::Tuple(..) => "$this->value".to_owned(),
                    _ => object,
                };
                format!(
                    "['{}' => {name}, '{}' => {payload}]",
                    escape_php(tag),
                    escape_php(content)
                )
            }
            (Tagging::Untagged, Variant::Unit(_)) => "null".into(),
            (Tagging::Untagged, Variant::Tuple(..)) => "$this->value".into(),
            (Tagging::Untagged, Variant::Struct(..)) => object,
        }
    }

    /// The variant of the externally tagged payload `$value`.
    fn decode_variant(&mut self, en: &str, v: &Variant, m: &Member) -> String {
        let class = format!("{en}_{}", v.name());

        match v {
            Variant::Unit(_) => format!("new {class}()"),
            Variant::Tuple(_, ty) => format!("new {class}({})", self.decode(ty, "$value")),
            Variant::Struct(_, fields) => {
                let args: Vec<String> = fields
                    .iter()
                    .filter_map(|(f, ty)| m.fields.get(f).filter(|m| !m.skip).map(|fm| (f, ty, fm)))
                    .map(|(f, ty, fm)| {
                        let value =
                            self.decode(ty, &format!("$a['{}'] ?? null", escape_php(&fm.name)));
                        format!("{}: {value}", php_member(f))
                    })
                    .collect();
                format!(
                    "(fn(array $a) => new {class}({}))(json_array($value))",
                    args.join(", ")
                )
            }
        }
    }

    /// The value of the decoded JSON `x` as `ty`.
    pub(crate) fn decode(&mut self, ty: &Ty, x: &str) -> String {
        match ty {
            Ty::Unit => "null".into(),
            Ty::Bool => format!("json_bool({x})"),
            Ty::Int(_) => format!("json_int({x})"),
            Ty::Float => format!("json_float({x})"),
            Ty::Str => format!("json_string({x})"),
            Ty::List(inner) => format!("json_list({x}, {})", self.decoder(inner)),
            Ty::Option(inner) => format!("json_option({x}, {})", self.decoder(inner)),
            Ty::Tuple(items) => {
                let items: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(i, t)| self.decode(t, &format!("$a[{i}] ?? null")))
                    .collect();
                format!("(fn(array $a) => [{}])(json_array({x}))", items.join(", "))
            }
            Ty::Named(name, _) => match self.alias(name) {
                Some(alias) => self.decode(&alias, x),
                None => format!("{name}::fromJson({x})"),
            },
            Ty::Ref(inner) => self.decode(inner, x),
            _ => x.into(),
        }
    }

    /// The callable decoding a value as `ty`.
    fn decoder(&mut self, ty: &Ty) -> String {
        match ty {
            Ty::Bool => "json_bool(...)".into(),
            Ty::Int(_) => "json_int(...)".into(),
            Ty::Float => "json_float(...)".into(),
            Ty::Str => "json_string(...)".into(),
            Ty::Named(name, _) => match self.alias(name) {
                Some(alias) => self.decoder(&alias),
                None => format!("{name}::fromJson(...)"),
            },
            ty => format!("fn(mixed $x) => {}", self.decode(ty, "$x")),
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

    /// A PHP doc comment of the documentation and the tags.
    fn php_doc(&mut self, indent: usize, doc: Option<&str>, tags: &[String]) {
        let doc = doc.map(|d| d.replace("*/", "*\\/"));
        let mut lines: Vec<&str> = doc.iter().flat_map(|d| d.lines()).collect();

        if !lines.is_empty() && !tags.is_empty() {
            lines.push("");
        }

        lines.extend(tags.iter().map(String::as_str));

        match lines.as_slice() {
            [] => return,
            [line] => {
                self.line(indent, &format!("/** {line} */"));
                return;
            }
            _ => {}
        }

        self.line(indent, "/**");

        for line in lines {
            self.line(
                indent,
                &format!(" *{}{line}", if line.is_empty() { "" } else { " " }),
            );
        }

        self.line(indent, " */");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::pass::Passes;
    use crate::codegen::pass::Resolve;
    use crate::codegen::php::PhpConfig;
    use crate::codegen::test_utilities::lower;

    /// The declarations of the wire types `data` and what they reach,
    /// declared after `Root`.
    fn declared(source: &str, data: &[&str]) -> Php {
        let (mut m, errors) = lower(&format!("pub struct Root;\n{source}"), &[], data);
        assert_eq!(errors, Vec::<String>::new());
        Passes::new().with(Resolve).run(&mut m, &mut |_, _| {});
        let config = PhpConfig {
            header: "// header".into(),
            namespace: "Test".into(),
            types_require: String::new(),
        };
        Emitter::new(&m, &config).types()
    }

    /// The code after the JSON helpers.
    fn declarations(php: &Php) -> &str {
        php.code.split_once(JSON).expect("helpers").1
    }

    mod emitter {
        use super::*;

        mod types {
            use super::*;

            #[test]
            fn types_should_declare_the_structs_as_serde_serializes_them() {
                let php = declared(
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

                assert_eq!(php.unsupported, Vec::<String>::new());
                assert_eq!(
                    declarations(&php),
                    "\n/** @phpstan-sealed E_A|E_B */\nabstract class E implements \\JsonSerializable {\n    public static function A(): E_A {\n        return new E_A();\n    }\n\n    public static function B(int $value): E_B {\n        return new E_B($value);\n    }\n\n    public static function fromJson(mixed $json): self {\n        [$tag, $value] = json_variant($json);\n\n        return match ($tag) {\n            'A' => new E_A(),\n            'B' => new E_B(json_int($value)),\n            default => throw new \\UnexpectedValueException('unknown variant of E: ' . $tag),\n        };\n    }\n}\n\nfinal class E_A extends E {\n    public function jsonSerialize(): mixed {\n        return 'A';\n    }\n}\n\nfinal class E_B extends E {\n    public function __construct(public int $value) {}\n\n    public function jsonSerialize(): mixed {\n        return ['B' => $this->value];\n    }\n}\n\n/**\n * A\n *\n * *\\/ b\n */\nclass Named implements \\JsonSerializable {\n    /**\n     * @param array{int, float} $e\n     * @param null $i\n     * @param array<int> $j\n     * @param array<bool> $n\n     * @param array<float> $o\n     * @param array<string> $p\n     * @param array<int> $q\n     * @param array<Unit> $r\n     * @param array<bool|null> $c\n     */\n    public function __construct(\n        /** a */\n        public int $a,\n        public array $e,\n        public mixed $g,\n        public Unit $h,\n        public mixed $i,\n        public array $j,\n        public array $n,\n        public array $o,\n        public array $p,\n        public array $q,\n        public array $r,\n        public int $s,\n        public bool $u,\n        public string $v,\n        public string|null $b = null,\n        public array $c = [],\n        public E $k = new E_A(),\n        public int|null $l = null,\n        public E $m = new E_A(),\n        public P $t = new P_B(new E_B(1)),\n    ) {}\n\n    public function jsonSerialize(): mixed {\n        $json = [\n            'a' => $this->a,\n            'b' => $this->b,\n            'c' => $this->c,\n            'e\\'f' => $this->e,\n            'g' => $this->g,\n            'h' => $this->h,\n            'i' => $this->i,\n            'j' => $this->j,\n            'k' => $this->k,\n            'l' => $this->l,\n            'm' => $this->m,\n            'n' => $this->n,\n            'o' => $this->o,\n            'p' => $this->p,\n            'q' => $this->q,\n            'r' => $this->r,\n            's' => $this->s,\n            't' => $this->t,\n            'u' => $this->u,\n            'v' => $this->v,\n        ];\n        if ($this->l === null) {\n            unset($json['l']);\n        }\n        if ($this->m == new E_A()) {\n            unset($json['m']);\n        }\n        return $json;\n    }\n\n    public static function fromJson(mixed $json): self {\n        $a = json_array($json);\n        return new self(\n            a: json_int($a['a'] ?? null),\n            b: json_option($a['b'] ?? null, json_string(...)),\n            c: array_key_exists('c', $a) ? json_list($a['c'], fn(mixed $x) => json_option($x, json_bool(...))) : [],\n            e: (fn(array $a) => [json_int($a[0] ?? null), json_float($a[1] ?? null)])(json_array($a['e\\'f'] ?? null)),\n            g: $a['g'] ?? null,\n            h: Unit::fromJson($a['h'] ?? null),\n            i: null,\n            j: json_list($a['j'] ?? null, json_int(...)),\n            k: array_key_exists('k', $a) ? E::fromJson($a['k']) : new E_A(),\n            l: json_option($a['l'] ?? null, json_int(...)),\n            m: array_key_exists('m', $a) ? E::fromJson($a['m']) : new E_A(),\n            n: json_list($a['n'] ?? null, json_bool(...)),\n            o: json_list($a['o'] ?? null, json_float(...)),\n            p: json_list($a['p'] ?? null, json_string(...)),\n            q: json_list($a['q'] ?? null, json_int(...)),\n            r: json_list($a['r'] ?? null, Unit::fromJson(...)),\n            s: json_int($a['s'] ?? null),\n            t: array_key_exists('t', $a) ? P::fromJson($a['t']) : new P_B(new E_B(1)),\n            u: json_bool($a['u'] ?? null),\n            v: json_string($a['v'] ?? null),\n        );\n    }\n}\n\nclass Nothing implements \\JsonSerializable {\n    public function jsonSerialize(): mixed {\n        return new \\stdClass();\n    }\n\n    public static function fromJson(mixed $json): self {\n        return new self();\n    }\n}\n\n/** @phpstan-sealed P_A|P_B */\nabstract class P implements \\JsonSerializable {\n    public static function A(): P_A {\n        return new P_A();\n    }\n\n    public static function B(E $value): P_B {\n        return new P_B($value);\n    }\n\n    public static function fromJson(mixed $json): self {\n        [$tag, $value] = json_variant($json);\n\n        return match ($tag) {\n            'A' => new P_A(),\n            'B' => new P_B(E::fromJson($value)),\n            default => throw new \\UnexpectedValueException('unknown variant of P: ' . $tag),\n        };\n    }\n}\n\nfinal class P_A extends P {\n    public function jsonSerialize(): mixed {\n        return 'A';\n    }\n}\n\nfinal class P_B extends P {\n    public function __construct(public E $value) {}\n\n    public function jsonSerialize(): mixed {\n        return ['B' => $this->value];\n    }\n}\n\nclass Skipped implements \\JsonSerializable {\n    public function __construct(public int $_0) {}\n\n    public function jsonSerialize(): mixed {\n        return [$this->_0];\n    }\n\n    public static function fromJson(mixed $json): self {\n        $a = json_array($json);\n        return new self(json_int($a[0] ?? null));\n    }\n}\n\nclass Unit implements \\JsonSerializable {\n    public function jsonSerialize(): mixed {\n        return null;\n    }\n\n    public static function fromJson(mixed $json): self {\n        return new self();\n    }\n}\n\n"
                );
            }

            #[test]
            fn types_should_declare_the_enums_in_their_tagging() {
                let php = declared(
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
                    php.unsupported,
                    [
                        "Adjacent: `decoding an enum not externally tagged`",
                        "Internal: `decoding an enum not externally tagged`",
                        "Untagged: `decoding an enum not externally tagged`",
                    ]
                );
                assert_eq!(
                    php.notes,
                    [
                        "Empty: an enum without variants is not declared",
                        "Skipped: an enum without variants is not declared",
                    ]
                );
                assert_eq!(
                    declarations(&php),
                    "\n/** @phpstan-sealed Adjacent_A|Adjacent_B|Adjacent_C */\nabstract class Adjacent implements \\JsonSerializable {\n    public static function A(): Adjacent_A {\n        return new Adjacent_A();\n    }\n\n    public static function B(int $value): Adjacent_B {\n        return new Adjacent_B($value);\n    }\n\n    public static function C(int $a): Adjacent_C {\n        return new Adjacent_C($a);\n    }\n}\n\nfinal class Adjacent_A extends Adjacent {\n    public function jsonSerialize(): mixed {\n        return ['t' => 'A'];\n    }\n}\n\nfinal class Adjacent_B extends Adjacent {\n    public function __construct(public int $value) {}\n\n    public function jsonSerialize(): mixed {\n        return ['t' => 'B', 'c' => $this->value];\n    }\n}\n\nfinal class Adjacent_C extends Adjacent {\n    public function __construct(public int $a) {}\n\n    public function jsonSerialize(): mixed {\n        return ['t' => 'C', 'c' => ['a' => $this->a]];\n    }\n}\n\n/** K */\nenum Backed: string {\n    /** a */\n    case A = 'A';\n    case B = 'b\\'';\n\n    public static function fromJson(mixed $json): self {\n        return self::from(json_string($json));\n    }\n}\n\n/**\n * E\n *\n * @phpstan-sealed External_A|External_B|External_C|External_D\n */\nabstract class External implements \\JsonSerializable {\n    /** a */\n    public static function A(): External_A {\n        return new External_A();\n    }\n\n    public static function B(int $value): External_B {\n        return new External_B($value);\n    }\n\n    /**\n     * @param array{int, string} $value\n     */\n    public static function C(array $value): External_C {\n        return new External_C($value);\n    }\n\n    public static function D(int $a, int|null $c): External_D {\n        return new External_D($a, $c);\n    }\n\n    public static function fromJson(mixed $json): self {\n        [$tag, $value] = json_variant($json);\n\n        return match ($tag) {\n            'A' => new External_A(),\n            'B' => new External_B(json_int($value)),\n            'C' => new External_C((fn(array $a) => [json_int($a[0] ?? null), json_string($a[1] ?? null)])(json_array($value))),\n            'D' => (fn(array $a) => new External_D(a: json_int($a['a'] ?? null), c: json_option($a['x'] ?? null, json_int(...))))(json_array($value)),\n            default => throw new \\UnexpectedValueException('unknown variant of External: ' . $tag),\n        };\n    }\n}\n\nfinal class External_A extends External {\n    public function jsonSerialize(): mixed {\n        return 'A';\n    }\n}\n\nfinal class External_B extends External {\n    public function __construct(public int $value) {}\n\n    public function jsonSerialize(): mixed {\n        return ['B' => $this->value];\n    }\n}\n\nfinal class External_C extends External {\n    /**\n     * @param array{int, string} $value\n     */\n    public function __construct(public array $value) {}\n\n    public function jsonSerialize(): mixed {\n        return ['C' => $this->value];\n    }\n}\n\nfinal class External_D extends External {\n    public function __construct(public int $a, public int|null $c) {}\n\n    public function jsonSerialize(): mixed {\n        return ['D' => ['a' => $this->a, 'x' => $this->c]];\n    }\n}\n\nclass Inner implements \\JsonSerializable {\n    public function __construct(\n        public int $b,\n    ) {}\n\n    public function jsonSerialize(): mixed {\n        return [\n            'b' => $this->b,\n        ];\n    }\n\n    public static function fromJson(mixed $json): self {\n        $a = json_array($json);\n        return new self(\n            b: json_int($a['b'] ?? null),\n        );\n    }\n}\n\n/** @phpstan-sealed Internal_A|Internal_B|Internal_C */\nabstract class Internal implements \\JsonSerializable {\n    public static function A(): Internal_A {\n        return new Internal_A();\n    }\n\n    public static function B(int $a): Internal_B {\n        return new Internal_B($a);\n    }\n\n    public static function C(Inner $value): Internal_C {\n        return new Internal_C($value);\n    }\n}\n\nfinal class Internal_A extends Internal {\n    public function jsonSerialize(): mixed {\n        return ['t' => 'A'];\n    }\n}\n\nfinal class Internal_B extends Internal {\n    public function __construct(public int $a) {}\n\n    public function jsonSerialize(): mixed {\n        return ['t' => 'B', 'a' => $this->a];\n    }\n}\n\nfinal class Internal_C extends Internal {\n    public function __construct(public Inner $value) {}\n\n    public function jsonSerialize(): mixed {\n        return array_merge(['t' => 'C'], json_array($this->value->jsonSerialize()));\n    }\n}\n\n/** @phpstan-sealed Untagged_A|Untagged_B|Untagged_C */\nabstract class Untagged implements \\JsonSerializable {\n    public static function A(): Untagged_A {\n        return new Untagged_A();\n    }\n\n    public static function B(int $value): Untagged_B {\n        return new Untagged_B($value);\n    }\n\n    public static function C(int $a): Untagged_C {\n        return new Untagged_C($a);\n    }\n}\n\nfinal class Untagged_A extends Untagged {\n    public function jsonSerialize(): mixed {\n        return null;\n    }\n}\n\nfinal class Untagged_B extends Untagged {\n    public function __construct(public int $value) {}\n\n    public function jsonSerialize(): mixed {\n        return $this->value;\n    }\n}\n\nfinal class Untagged_C extends Untagged {\n    public function __construct(public int $a) {}\n\n    public function jsonSerialize(): mixed {\n        return ['a' => $this->a];\n    }\n}\n\n"
                );
            }

            #[test]
            fn types_should_report_the_types_serde_does_not_serialize() {
                let php = declared(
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
                    php.unsupported,
                    [
                        "Flattened: `a flattened field`",
                        "Tagged: `decoding an enum not externally tagged`",
                        "Tagged: `an internally tagged variant of no struct`",
                        "Tagged: `an internally tagged variant of no struct`",
                        "Two: `a transparent struct without one field`",
                        "Uses: `Plain is no serde type`",
                    ]
                );
                assert_eq!(
                    declarations(&php),
                    "\n/** @phpstan-sealed Tagged_A|Tagged_B */\nabstract class Tagged implements \\JsonSerializable {\n    public static function A(int $value): Tagged_A {\n        return new Tagged_A($value);\n    }\n\n    public static function B(int $value): Tagged_B {\n        return new Tagged_B($value);\n    }\n}\n\nfinal class Tagged_A extends Tagged {\n    public function __construct(public int $value) {}\n\n    public function jsonSerialize(): mixed {\n        return unsupported();\n    }\n}\n\nfinal class Tagged_B extends Tagged {\n    public function __construct(public int $value) {}\n\n    public function jsonSerialize(): mixed {\n        return unsupported();\n    }\n}\n\nclass Uses implements \\JsonSerializable {\n    public function __construct(\n        public Plain $a,\n    ) {}\n\n    public function jsonSerialize(): mixed {\n        return [\n            'a' => $this->a,\n        ];\n    }\n\n    public static function fromJson(mixed $json): self {\n        $a = json_array($json);\n        return new self(\n            a: Plain::fromJson($a['a'] ?? null),\n        );\n    }\n}\n\n"
                );
            }
        }
    }
}
