//! [`Emitter::client`]: the Python client of an API crate.

use super::Emitter;
use super::Kind;
use super::Python;
use crate::codegen::lowered::*;

impl Emitter<'_> {
    /// The [client](crate::SourceCrate::lower_client) module: the consts,
    /// the traits as the abstract classes the target implements, the
    /// methods of the data types as functions and the builders as classes.
    /// The values of the calls returning a generic of the trait are decoded
    /// from their JSON.
    pub fn client(mut self) -> Python {
        let m = self.m;
        self.bounded = true;

        if !m.consts.is_empty() {
            self.out.push('\n');
        }

        for (name, value) in &m.consts {
            self.current = name.clone();
            let value = self.expr(value);
            self.exported.push(name.clone());
            self.line(0, &format!("{name} = {value}"));
        }

        for (name, sigs) in &m.traits {
            self.trait_type(name, sigs);
        }

        self.data_methods();

        for b in &m.builders {
            self.class(&m.classes[b]);
        }

        self.finish(true)
    }

    fn trait_type(&mut self, name: &str, sigs: &[Func]) {
        if sigs.is_empty() {
            return;
        }

        let mut bases: Vec<String> = self
            .m
            .supertraits
            .get(name)
            .into_iter()
            .flatten()
            .filter(|s| self.m.traits.get(*s).is_some_and(|sigs| !sigs.is_empty()))
            .cloned()
            .collect();
        bases.push("abc.ABC".into());
        self.imports.insert("import abc");
        self.exported.push(name.to_owned());
        self.out.push_str("\n\n");
        self.line(0, &format!("class {name}({}):", bases.join(", ")));

        for (i, f) in sigs.iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }

            if f.body.is_empty() {
                self.abstract_method(f);
            } else {
                self.func(f, 1, Kind::Method);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::python::PythonConfig;
    use crate::codegen::test_utilities::CLIENT;
    use crate::codegen::test_utilities::client_passed;
    use crate::codegen::test_utilities::client_passed_of;

    fn config() -> PythonConfig {
        PythonConfig {
            header: "# header".into(),
            runtime: "._runtime".into(),
            imports: vec![".types".into()],
        }
    }

    fn emitted(api: &str) -> Python {
        let m = client_passed(api);
        Emitter::new(&m, &config()).client()
    }

    mod emitter {
        use super::*;

        mod client {
            use super::*;

            #[test]
            fn client_should_emit_the_consts_traits_data_methods_and_builders() {
                let py = emitted(CLIENT);

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport abc\nfrom typing import Any\n\nfrom ._runtime import json_int, json_pair\nfrom .types import *\n\nPREFIX = \"/api\"\n\n\nclass Http(abc.ABC):\n    @abc.abstractmethod\n    def get(self, uri: str) -> tuple[int, Any]: ...\n\n    def status(self, uri: str) -> int:\n        return json_pair(self.get(uri), json_int, lambda x: None)[0]\n\n\ndef Kind_to_string(self: Kind) -> str:\n    if self == Kind.File:\n        return \"file\"\n    else:\n        return \"memory\"\n\n\nclass Api:\n    def __init__(self, client: Http, base: str, token: str | None) -> None:\n        self.client = client\n        self._base = base\n        self.token = token\n\n    @staticmethod\n    def new(client: Http, address: str) -> Api:\n        base = (address if address.startswith(\"http\") else \"http://\" + address + \"/api\")\n        return Api(client, base, None)\n\n    def base(self) -> str:\n        return self._base\n\n    def kind(self, kind: Kind, n: int) -> int:\n        def _closure0(tuple1: tuple[int, None]) -> int:\n            status = tuple1[0]\n            return status\n        return _closure0(json_pair(self.client.get(self._base + \"/\" + Kind_to_string(kind) + \"/\" + str(n)), json_int, lambda x: None))\n\n    def login(self) -> int:\n        tuple1 = self.client.get(self._base + \"/login\")\n        status = tuple1[0]\n        token = tuple1[1]\n        self.token = token\n        return status\n\n    def ping(self) -> int:\n        return self.client.status(self._base + \"/ping\")\n\n    def fail(self) -> int:\n        raise ApiError(1, \"fail\")\n\n\nclass ApiError(Exception):\n    def __init__(self, status: int, description: str) -> None:\n        self.status = status\n        self.description = description\n        super().__init__(self.to_string())\n\n    def to_string(self) -> str:\n        return str(self.status) + \": {\" + self.description + \"}\"\n\n\n__all__ = [\"PREFIX\", \"Api\", \"ApiError\", \"Http\", \"Kind_to_string\"]\n"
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
                let py = Emitter::new(&m, &config()).with_types(&types).client();

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport abc\nfrom typing import Any\n\nfrom ._runtime import json_int, json_list, json_pair\nfrom .types import *\n\n\nclass Http(abc.ABC):\n    @abc.abstractmethod\n    def get(self, uri: str) -> tuple[int, Any]: ...\n\n\nclass Api:\n    def __init__(self, client: Http) -> None:\n        self.client = client\n\n    def items(self, item: Item) -> tuple[int, list[Item]]:\n        return json_pair(self.client.get(\"/items\"), json_int, lambda x: json_list(x, Item.from_json))\n\n\n__all__ = [\"Api\", \"Http\"]\n"
                );
            }

            #[test]
            fn client_should_emit_the_provided_methods_of_the_traits_after_their_supertraits() {
                let py = emitted(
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

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport abc\n\nfrom .types import *\n\n\nclass Base(abc.ABC):\n    @abc.abstractmethod\n    def b(self) -> int: ...\n\n\nclass Provided(Base, abc.ABC):\n    def p(self) -> int:\n        return self.b()\n\n\nclass B:\n    def __init__(self, t: Provided) -> None:\n        self.t = t\n\n    def g(self) -> int:\n        return self.t.p()\n\n\n__all__ = [\"B\", \"Base\", \"Provided\"]\n"
                );
            }

            #[test]
            fn client_should_emit_traits_without_provided_methods_as_interfaces() {
                let py = emitted(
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

                assert_eq!(py.unsupported, Vec::<String>::new());
                assert_eq!(
                    py.code,
                    "# header\n\nfrom __future__ import annotations\n\nimport abc\n\nfrom .types import *\n\n\nclass Plain(abc.ABC):\n    @abc.abstractmethod\n    def f(self) -> int: ...\n\n\nclass B:\n    def __init__(self, t: Plain) -> None:\n        self.t = t\n\n    def g(self) -> int:\n        return self.t.f()\n\n\n__all__ = [\"B\", \"Plain\"]\n"
                );
            }
        }
    }
}
