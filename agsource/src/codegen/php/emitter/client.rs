//! [`Emitter::client`]: the PHP client of an API crate.

use super::Emitter;
use super::Php;
use crate::codegen::lowered::*;

impl Emitter<'_> {
    /// The [client](crate::SourceCrate::lower_client) module: the consts,
    /// the traits as the types the target implements (an abstract class
    /// when they provide methods), the methods of the data types as
    /// functions and the builders as classes. The values of the calls
    /// returning a generic of the trait are decoded from their JSON.
    pub fn client(mut self) -> Php {
        let m = self.m;
        self.bounded = true;

        for (name, value) in &m.consts {
            self.current = name.clone();
            let value = self.expr(value);
            self.line(0, &format!("const {name} = {value};\n"));
        }

        for (name, sigs) in &m.traits {
            self.trait_type(name, sigs);
        }

        self.data_methods();

        for b in &m.builders {
            self.class(&m.classes[b]);
        }

        Php {
            code: self.php_header() + &self.out,
            notes: self.notes,
            unsupported: self.unsupported,
        }
    }

    fn trait_type(&mut self, name: &str, sigs: &[Func]) {
        let supers = self.m.supertraits.get(name).cloned().unwrap_or_default();

        if sigs.is_empty() {
            return;
        }

        if sigs.iter().all(|f| f.body.is_empty()) {
            let extends = if supers.is_empty() {
                String::new()
            } else {
                format!(" extends {}", supers.join(", "))
            };
            self.line(0, &format!("interface {name}{extends} {{"));

            for f in sigs {
                self.abstract_method(f, "public ");
            }

            self.line(0, "}\n");
            return;
        }

        if !supers.is_empty() {
            self.current = name.to_owned();
            self.unsupported("a trait with provided methods and supertraits");
        }

        self.line(0, &format!("abstract class {name} {{"));

        for (i, f) in sigs.iter().enumerate() {
            if i > 0 {
                self.line(0, "");
            }

            if f.body.is_empty() {
                self.abstract_method(f, "abstract public ");
            } else {
                self.func(f, 1, "public ");
            }
        }

        self.line(0, "}\n");
    }

    fn abstract_method(&mut self, f: &Func, prefix: &str) {
        self.current = f.name.clone();
        self.generics = f.generics.clone();
        self.docblock(1, &f.params, Some(&f.ret));
        let signature = self.signature(f, prefix);
        self.line(1, &format!("{signature};"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::php::PhpConfig;
    use crate::codegen::test_utilities::CLIENT;
    use crate::codegen::test_utilities::client_passed;
    use crate::codegen::test_utilities::client_passed_of;

    fn emitted(api: &str) -> Php {
        let m = client_passed(api);
        let config = PhpConfig {
            header: "// header".into(),
            namespace: "Test".into(),
            types_require: "types".into(),
        };
        Emitter::new(&m, &config).client()
    }

    mod emitter {
        use super::*;

        mod client {
            use super::*;

            #[test]
            fn client_should_emit_the_consts_traits_data_methods_and_builders() {
                let php = emitted(CLIENT);

                assert_eq!(php.unsupported, Vec::<String>::new());
                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nrequire_once __DIR__ . '/types.php';\n\nconst PREFIX = '/api';\n\nabstract class Http {\n    /**\n     * @return array{int, mixed}\n     */\n    abstract public function get(string $uri): array;\n\n    public function status(string $uri): int {\n        return (fn(array $a) => [json_int($a[0] ?? null), null])(json_array($this->get($uri)))[0];\n    }\n}\n\nfunction Kind_to_string(Kind $self): string {\n    if ($self === Kind::File) {\n        return 'file';\n    } else {\n        return 'memory';\n    }\n}\n\nclass Api {\n    public function __construct(public Http $client, public string $base, public string|null $token) {}\n\n    public static function new(Http $client, string $address): Api {\n        $base = (str_starts_with($address, 'http') ? $address : 'http://' . $address . '/api');\n        return new Api($client, $base, null);\n    }\n\n    public function base(): string {\n        return $this->base;\n    }\n\n    /**\n     * @phpstan-impure\n     */\n    public function kind(Kind $kind, int $n): int {\n        return (function ($tuple1) {\n            $status = $tuple1[0];\n            return $status;\n        })((fn(array $a) => [json_int($a[0] ?? null), null])(json_array($this->client->get($this->base . '/' . Kind_to_string($kind) . '/' . $n))));\n    }\n\n    /**\n     * @phpstan-impure\n     */\n    public function login(): int {\n        $tuple1 = $this->client->get($this->base . '/login');\n        $status = $tuple1[0];\n        $token = $tuple1[1];\n        $this->token = $token;\n        return $status;\n    }\n\n    /**\n     * @phpstan-impure\n     */\n    public function ping(): int {\n        return $this->client->status($this->base . '/ping');\n    }\n\n    public function fail(): int {\n        throw new ApiError(1, 'fail');\n    }\n}\n\nclass ApiError extends \\Exception {\n    public function __construct(public int $status, public string $description) { parent::__construct($this->to_string()); }\n\n    public function to_string(): string {\n        return $this->status . ': {' . $this->description . '}';\n    }\n}\n\n"
                );
            }

            #[test]
            fn client_should_name_and_decode_the_types_of_the_types_module() {
                let m = client_passed_of(
                    r#"pub trait Http {
    async fn get<T>(&self, uri: &str) -> (u16, T);
}
pub struct Api<C: Http> {
    client: C,
}
impl<C: Http> Api<C> {
    pub async fn items(&self, item: &c::Item) -> (u16, Vec<c::Item>) {
        self.client.get("/items").await
    }
}
"#,
                    "pub struct Item;",
                );
                let types = Module {
                    classes: [(
                        "Item".to_owned(),
                        Class {
                            name: "Item".into(),
                            generics: Vec::new(),
                            fields: Vec::new(),
                            methods: Vec::new(),
                            trait_impls: Default::default(),
                        },
                    )]
                    .into_iter()
                    .collect(),
                    ..Module::default()
                };
                let config = PhpConfig::default();

                let php = Emitter::new(&m, &config).with_types(&types).client();

                assert_eq!(php.unsupported, Vec::<String>::new());
                assert_eq!(
                    php.code,
                    "<?php\n\n\ninterface Http {\n    /**\n     * @return array{int, mixed}\n     */\n    public function get(string $uri): array;\n}\n\nclass Api {\n    public function __construct(public Http $client) {}\n\n    /**\n     * @return array{int, array<Item>}\n     * @phpstan-impure\n     */\n    public function items(Item $item): array {\n        return (fn(array $a) => [json_int($a[0] ?? null), json_list($a[1] ?? null, Item::fromJson(...))])(json_array($this->client->get('/items')));\n    }\n}\n\n"
                );
            }

            #[test]
            fn client_should_report_a_trait_with_provided_methods_and_supertraits() {
                let php = emitted(
                    r#"pub trait Base {
    fn b(&self) -> u8;
}
pub trait Provided: Base {
    fn p(&self) -> u8 {
        self.b()
    }
}
pub struct B<T: Provided> {
    t: T,
}
impl<T: Provided> B<T> {
    pub fn g(&self) -> u8 {
        self.t.p()
    }
}
"#,
                );

                assert_eq!(
                    php.unsupported,
                    ["Provided: `a trait with provided methods and supertraits`"]
                );
            }

            #[test]
            fn client_should_emit_traits_without_provided_methods_as_interfaces() {
                let php = emitted(
                    r#"pub mod util {}
pub use std::fmt;
pub type Num<'a, T> = &'a T;
pub trait Base {
    fn b(&self) -> u8;
}
pub trait Plain: Base + Send {
    fn f(&self) -> u8;
}
pub trait Marker {}
impl Marker for (u8, u8) {}
impl Base for u8 {
    fn b(&self) -> u8 {
        1
    }
}
pub struct B<T: Plain + Marker> {
    t: T,
}
impl<T: Plain + Marker> B<T> {
    pub fn g(&self) -> Num<'static, u8> {
        &self.t.f()
    }
}
"#,
                );

                assert_eq!(php.unsupported, Vec::<String>::new());
                assert_eq!(
                    php.code,
                    "<?php\n// header\n\nnamespace Test;\n\nrequire_once __DIR__ . '/types.php';\n\ninterface Plain extends Base {\n    public function f(): int;\n}\n\nclass B {\n    public function __construct(public Plain $t) {}\n\n    /**\n     * @phpstan-impure\n     */\n    public function g(): int {\n        return $this->t->f();\n    }\n}\n\n"
                );
            }
        }
    }
}
