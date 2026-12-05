//! The `DbType` impls `#[derive(DbType)]` and `#[derive(DbElement)]` make for the structs of a
//! test crate, the [trait impls](Class::trait_impls) of their classes in the lowered module: the
//! methods the clients call, `db_keys` and `db_element_id`.

use agsource::Error;
use agsource::SourceCrate;
use agsource::codegen::ir;
use agsource::codegen::lowered::Class;
use agsource::codegen::lowered::Expr;
use agsource::codegen::lowered::Func;
use agsource::codegen::lowered::K;
use agsource::codegen::lowered::Lit;
use agsource::codegen::lowered::Module;
use agsource::codegen::lowered::Ty;

const DB_TYPE: &str = "DbType";
const DB_ELEMENT: &str = "DbElement";
const DB_VALUE: &str = "DbValue";
const DB_ID: &str = "db_id";

/// Adds the impls of the structs of `tests` deriving [`DB_TYPE`] or [`DB_ELEMENT`] to their
/// classes among the [test types](Module::test_types) of `m`.
pub(crate) fn derive_db_types(tests: &SourceCrate, m: &mut Module) -> Vec<Error> {
    let mut errors = Vec::new();
    let (items, _) = tests.ir(tests.item_ids());

    for (id, item) in items {
        let ir::ItemKind::Struct(s) = &item.kind else {
            continue;
        };
        let element = match derived(&item.attrs) {
            Some(element) => element,
            None => continue,
        };
        let Some(class) = m
            .classes
            .get_mut(&s.name)
            .filter(|_| m.test_types.contains(&s.name))
        else {
            continue;
        };
        let error = |message: String| Error::Lowering {
            path: tests
                .file(tests.module(id.module()).file())
                .path()
                .to_owned(),
            line: 0,
            item: s.name.clone(),
            message,
        };

        match keys(&s.fields) {
            Ok(keys) => impl_db_type(class, &keys, element.then_some(s.name.as_str())),
            Err(message) => errors.push(error(message)),
        }
    }

    errors
}

/// Whether the attributes derive [`DB_ELEMENT`], `None` if neither it nor [`DB_TYPE`].
fn derived(attrs: &[ir::Attr]) -> Option<bool> {
    let derives: Vec<&str> = attrs
        .iter()
        .filter_map(|a| match a {
            ir::Attr::Meta(meta) => meta.strip_prefix("derive(")?.strip_suffix(')'),
            ir::Attr::Doc(_) => None,
        })
        .flat_map(|list| list.split(','))
        .filter_map(|path| path.rsplit("::").next())
        .map(str::trim)
        .collect();

    if derives.contains(&DB_ELEMENT) {
        Some(true)
    } else if derives.contains(&DB_TYPE) {
        Some(false)
    } else {
        None
    }
}

/// The database keys of the fields: their names but `db_id` and the skipped ones, none if a
/// field other than `db_id` is an `Option`.
fn keys(fields: &ir::Fields) -> Result<Vec<String>, String> {
    let ir::Fields::Named(fields) = fields else {
        return Err("a struct without named fields".into());
    };
    let mut keys = Vec::new();
    let mut optional = false;

    for f in fields {
        let name = f.name.clone().unwrap_or_default();

        if name == DB_ID {
            continue;
        }

        optional |= is_option(&f.ty);
        let mut key = Some(name.clone());

        for option in agdb_options(&f.attrs) {
            match option.split_once('=') {
                None if option == "skip" => key = None,
                Some((rename, value)) if rename.trim() == "rename" => {
                    let value = value.trim();
                    key = Some(
                        value
                            .strip_prefix('"')
                            .and_then(|v| v.strip_suffix('"'))
                            .ok_or_else(|| format!("the rename `{value}` of `{name}`"))?
                            .to_owned(),
                    );
                }
                _ => return Err(format!("`#[agdb({option})]` of `{name}`")),
            }
        }

        keys.extend(key);
    }

    Ok(if optional { Vec::new() } else { keys })
}

/// The options of the `#[agdb(..)]` attributes.
fn agdb_options(attrs: &[ir::Attr]) -> Vec<String> {
    attrs
        .iter()
        .filter_map(|a| match a {
            ir::Attr::Meta(meta) => meta.strip_prefix("agdb(")?.strip_suffix(')'),
            ir::Attr::Doc(_) => None,
        })
        .flat_map(|list| list.split(','))
        .map(|option| option.trim().to_owned())
        .collect()
}

/// Whether the type is a path with a segment `Option<T>`.
fn is_option(ty: &ir::Type) -> bool {
    let ir::Type::Path(path) = ty else {
        return false;
    };

    path.segments.iter().any(|s| {
        s.name == "Option"
            && matches!(&s.args, ir::Args::Angle(args) if matches!(args.first(), Some(ir::GenericArg::Type(_))))
    })
}

/// The impl of [`DB_TYPE`] of the `keys`, with the `element` id of a [`DB_ELEMENT`].
fn impl_db_type(class: &mut Class, keys: &[String], element: Option<&str>) {
    let value = |s: &str| {
        Expr::variant(
            DB_VALUE,
            "String",
            Some(Expr::typed(K::Lit(Lit::Str(s.to_owned())), Ty::Str)),
        )
    };
    let list = Ty::List(Box::new(Ty::named(DB_VALUE)));
    let option = Ty::Option(Box::new(Ty::named(DB_VALUE)));
    let keys = Expr::typed(
        K::Array(keys.iter().map(|k| value(k)).collect()),
        list.clone(),
    );
    let id = Expr::typed(
        K::Variant {
            en: "Option".into(),
            var: element.map_or("None", |_| "Some").into(),
            payload: element.map(|e| value(e).boxed()),
        },
        option.clone(),
    );

    class.trait_impls.insert(
        DB_TYPE.into(),
        vec![
            Func::new("db_keys", Vec::new(), list, vec![keys]),
            Func::new("db_element_id", Vec::new(), option, vec![id]),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(name: &str, args: ir::Args) -> ir::Type {
        ir::Type::Path(ir::Path {
            leading_colon: false,
            segments: vec![ir::Segment {
                name: name.into(),
                args,
            }],
            target: ir::Target::Generic,
        })
    }

    fn metas(attrs: &[&str]) -> Vec<ir::Attr> {
        attrs.iter().map(|a| ir::Attr::Meta((*a).into())).collect()
    }

    fn field(name: &str, ty: ir::Type, attrs: &[&str]) -> ir::Field {
        ir::Field {
            attrs: metas(attrs),
            vis: ir::Vis::Private,
            name: Some(name.into()),
            ty,
        }
    }

    fn plain(name: &str, attrs: &[&str]) -> ir::Field {
        field(name, path("i64", ir::Args::None), attrs)
    }

    fn option(name: &str) -> ir::Field {
        let inner = path("u64", ir::Args::None);
        let args = ir::Args::Angle(vec![ir::GenericArg::Type(inner)]);
        field(name, path("Option", args), &[])
    }

    fn value(s: &str) -> Expr {
        Expr::variant(
            DB_VALUE,
            "String",
            Some(Expr::typed(K::Lit(Lit::Str(s.into())), Ty::Str)),
        )
    }

    #[test]
    fn derived_of_an_element_a_type_or_neither() {
        assert_eq!(
            derived(&metas(&["derive(Default, agdb::DbElement)"])),
            Some(true)
        );
        assert_eq!(
            derived(&metas(&["derive(Default)", "derive(DbType)"])),
            Some(false)
        );
        assert_eq!(derived(&metas(&["derive(Default)", "agdb(DbType)"])), None);
    }

    #[test]
    fn keys_of_the_named_fields_but_the_id_and_the_skipped_ones_renamed() {
        let fields = ir::Fields::Named(vec![
            option(DB_ID),
            plain("a", &[]),
            plain("b", &["agdb(skip)"]),
            plain("c", &["agdb(rename = \"d\")"]),
        ]);

        assert_eq!(keys(&fields), Ok(vec!["a".to_owned(), "d".to_owned()]));
    }

    #[test]
    fn keys_none_with_an_optional_field() {
        let fields = ir::Fields::Named(vec![plain("a", &[]), option("b")]);

        assert_eq!(keys(&fields), Ok(Vec::new()));
    }

    #[test]
    fn keys_error_of_a_flattened_field_a_bad_rename_and_no_named_fields() {
        let flattened = ir::Fields::Named(vec![plain("a", &["agdb(flatten)"])]);
        let renamed = ir::Fields::Named(vec![plain("a", &["agdb(rename = d)"])]);

        assert_eq!(keys(&flattened), Err("`#[agdb(flatten)]` of `a`".into()));
        assert_eq!(keys(&renamed), Err("the rename `d` of `a`".into()));
        assert_eq!(
            keys(&ir::Fields::Unit),
            Err("a struct without named fields".into())
        );
    }

    #[test]
    fn impl_db_type_of_the_keys_and_the_element_id() {
        let mut class = Class {
            name: "E".into(),
            generics: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            trait_impls: Default::default(),
        };

        impl_db_type(&mut class, &["a".into()], Some("E"));

        let funcs = &class.trait_impls[DB_TYPE];
        assert_eq!(funcs[0].name, "db_keys");
        assert_eq!(funcs[0].body[0].k, K::Array(vec![value("a")]));
        assert_eq!(funcs[1].name, "db_element_id");
        assert_eq!(
            funcs[1].body[0].k,
            K::Variant {
                en: "Option".into(),
                var: "Some".into(),
                payload: Some(value("E").boxed()),
            }
        );
    }
}
