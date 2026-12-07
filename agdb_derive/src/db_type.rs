use proc_macro2::TokenStream;
use quote::quote;

const DB_ID: &str = "db_id";
const DB_ELEMENT_ID: &str = "db_element_id";
const AGDB: &str = "agdb";
const FLATTEN: &str = "flatten";
const SKIP: &str = "skip";
const RENAME: &str = "rename";

pub fn db_type_marker_derive(item: TokenStream) -> TokenStream {
    let input = match crate::parse_derive(item) {
        Ok(input) => input,
        Err(error) => return error,
    };
    let name = input.ident;

    quote! {
        impl ::agdb::DbTypeMarker for #name {}
    }
}

pub fn db_element_derive(item: TokenStream) -> TokenStream {
    derive_impl(item, true)
}

pub fn db_type_derive(item: TokenStream) -> TokenStream {
    derive_impl(item, false)
}

pub fn derive_impl(item: TokenStream, element_id: bool) -> TokenStream {
    let input = match crate::parse_derive(item) {
        Ok(input) => input,
        Err(error) => return error,
    };
    let name = input.ident;
    let syn::Data::Struct(data) = input.data else {
        return crate::compile_error(&name, "Only structs are supported");
    };
    let has_option = data.fields.iter().any(|f| {
        if let Some(ident) = &f.ident
            && ident != DB_ID
        {
            return is_option_type(f);
        }

        false
    });

    let db_id = impl_db_id(&data);
    let from_db_element = from_db_element(&data);
    let db_values = to_db_values(&data, if element_id { Some(name.clone()) } else { None });
    let keys = if has_option {
        quote! { Vec::new() }
    } else {
        db_keys(&data)
    };
    let element_id_tokens = if element_id {
        let element_id_str = name.to_string();
        quote! {
            #[track_caller]
            fn db_element_id() -> ::std::option::Option<::agdb::DbValue> {
                ::std::option::Option::Some(#element_id_str.into())
            }
        }
    } else {
        quote! {}
    };

    quote! {
        impl ::agdb::DbType for #name {
            type ValueType = #name;

            #[track_caller]
            fn db_id(&self) -> ::std::option::Option<::agdb::QueryId> {
                #db_id
            }

            #[track_caller]
            fn db_keys() -> ::std::vec::Vec<::agdb::DbValue> {
                #keys
            }

            #[track_caller]
            fn from_db_element(element: ::agdb::DbElement) -> std::result::Result<Self::ValueType, ::agdb::DbError> {
                #from_db_element
            }

            #[track_caller]
            fn to_db_values(&self) -> ::std::vec::Vec<::agdb::DbKeyValue> {
                #db_values
            }

            #element_id_tokens
        }

        impl TryFrom<&::agdb::DbElement> for #name {
            type Error = ::agdb::DbError;

            #[track_caller]
            fn try_from(value: &::agdb::DbElement) -> ::std::result::Result<Self, Self::Error> {
                use ::agdb::DbType;
                #name::from_db_element(value.clone())
            }
        }

        impl TryFrom<::agdb::DbElement> for #name {
            type Error = ::agdb::DbError;

            #[track_caller]
            fn try_from(value: ::agdb::DbElement) -> ::std::result::Result<Self, Self::Error> {
                use ::agdb::DbType;
                #name::from_db_element(value)
            }
        }

        impl TryFrom<agdb::QueryResult> for #name {
            type Error = agdb::DbError;

            #[track_caller]
            fn try_from(value: ::agdb::QueryResult) -> ::std::result::Result<Self, Self::Error> {
                use ::agdb::DbType;
                value
                    .elements
                    .into_iter()
                    .next()
                    .ok_or_else(|| Self::Error::db(::agdb::DbErrorType::NotEnoughData, "No element found"))?
                    .try_into()
            }
        }
    }
}

fn to_db_values(data: &syn::DataStruct, element_id: Option<syn::Ident>) -> TokenStream {
    let fields = data.fields.iter().filter_map(impl_to_db_value);

    let element_id_tokens = if let Some(element_id) = element_id {
        let element_id_str = element_id.to_string();
        quote! {
            fields.push((#DB_ELEMENT_ID.into(), ::std::option::Option::Some(#element_id_str.into())));
        }
    } else {
        quote! {}
    };

    quote! {
        let mut fields: ::std::vec::Vec<(::agdb::DbValue, ::std::option::Option<::agdb::DbValue>)> = ::std::vec::Vec::new();
        #(#fields)*
        #element_id_tokens
        ::agdb::DbFields(fields).into_db_values()
    }
}

fn db_keys(data: &syn::DataStruct) -> TokenStream {
    let keys = data.fields.iter().filter_map(impl_db_key);

    let q = quote! {
        let mut keys = vec![];
        #(#keys)*
        keys
    };

    q
}

fn impl_db_key(f: &syn::Field) -> Option<TokenStream> {
    if let Some(name) = &f.ident
        && name != DB_ID
        && !is_skip_type(f)
    {
        if is_flatten_type(f) {
            let ty = &f.ty;
            return Some(quote! {
                keys.extend(<#ty as ::agdb::DbType>::db_keys());
            });
        }

        let name_str = field_name(f);
        return Some(quote! {
            keys.push(#name_str.into());
        });
    }

    None
}

fn impl_to_db_value(f: &syn::Field) -> Option<TokenStream> {
    if let Some(name) = &f.ident
        && name != DB_ID
        && !is_skip_type(f)
    {
        let key = field_name(f);

        if is_option_type(f) {
            if is_flatten_type(f) {
                return Some(quote! {
                    if let ::std::option::Option::Some(value) = &self.#name {
                        let db_element_id: ::agdb::DbValue = #DB_ELEMENT_ID.into();
                        for kv in value.to_db_values() {
                            if kv.key != db_element_id {
                                fields.push((kv.key, ::std::option::Option::Some(kv.value)));
                            }
                        }
                    }
                });
            }

            return Some(quote! {
                fields.push((#key.into(), self.#name.as_ref().map(|value| value.clone().into())));
            });
        }

        if is_flatten_type(f) {
            return Some(quote! {
                let db_element_id: ::agdb::DbValue = #DB_ELEMENT_ID.into();
                for kv in self.#name.to_db_values() {
                    if kv.key != db_element_id {
                        fields.push((kv.key, ::std::option::Option::Some(kv.value)));
                    }
                }
            });
        }

        return Some(quote! {
            fields.push((#key.into(), ::std::option::Option::Some(self.#name.clone().into())));
        });
    }

    None
}

fn from_db_element(data: &syn::DataStruct) -> TokenStream {
    let keyed = data
        .fields
        .iter()
        .filter(|f| is_keyed(f))
        .map(field_name)
        .collect::<Vec<String>>();
    let mut distinct = Vec::<String>::new();
    keyed.iter().for_each(|key| {
        if !distinct.contains(key) {
            distinct.push(key.clone());
        }
    });
    let slots = distinct
        .iter()
        .enumerate()
        .map(|(index, _)| quote::format_ident!("__slot_{}", index))
        .collect::<Vec<_>>();
    let flatten_count = data
        .fields
        .iter()
        .filter(|f| f.ident.is_some() && is_flatten_type(f))
        .count();
    let mut uses = distinct.iter().map(|_| 0_usize).collect::<Vec<_>>();
    let mut flattened = 0;
    let fields = data
        .fields
        .iter()
        .filter_map(|f| {
            let slot = if is_keyed(f) {
                let key = field_name(f);
                let index = distinct.iter().position(|k| *k == key).unwrap_or_default();
                uses[index] += 1;
                let last = uses[index] == keyed.iter().filter(|k| **k == key).count();
                let slot = &slots[index];
                Some(if last {
                    quote! { #slot }
                } else {
                    quote! { #slot.clone() }
                })
            } else {
                None
            };
            let rest = if f.ident.is_some() && is_flatten_type(f) {
                flattened += 1;
                if flattened == flatten_count {
                    quote! { __rest }
                } else {
                    quote! { __rest.clone() }
                }
            } else {
                quote! {}
            };
            impl_from_db_element(f, slot, rest)
        })
        .collect::<Vec<_>>();
    let rest = if flatten_count == 0 {
        quote! {}
    } else {
        quote! { __rest.push(::agdb::DbKeyValue { key: __key, value: __value }); }
    };
    let declare_rest = if flatten_count == 0 {
        quote! {}
    } else {
        quote! { let mut __rest: ::std::vec::Vec<::agdb::DbKeyValue> = ::std::vec::Vec::new(); }
    };
    let take = if distinct.is_empty() && flatten_count == 0 {
        quote! {}
    } else if distinct.is_empty() {
        quote! {
            #declare_rest
            for ::agdb::DbKeyValue { key: __key, value: __value } in __values {
                #rest
            }
        }
    } else if flatten_count == 0 {
        quote! {
            #(let mut #slots: ::std::option::Option<::agdb::DbValue> = ::std::option::Option::None;)*
            for ::agdb::DbKeyValue { key: __key, value: __value } in __values {
                if let ::agdb::DbValue::String(__name) = &__key {
                    match __name.as_str() {
                        #(#distinct => {
                            if #slots.is_none() {
                                #slots = ::std::option::Option::Some(__value);
                            }
                            continue;
                        })*
                        _ => {}
                    }
                }
            }
        }
    } else {
        quote! {
            #(let mut #slots: ::std::option::Option<::agdb::DbValue> = ::std::option::Option::None;)*
            #declare_rest
            for ::agdb::DbKeyValue { key: __key, value: __value } in __values {
                if let ::agdb::DbValue::String(__name) = &__key {
                    match __name.as_str() {
                        #(#distinct => {
                            if #slots.is_none() {
                                #slots = ::std::option::Option::Some(__value.clone());
                            }
                        })*
                        _ => {}
                    }
                }
                #rest
            }
        }
    };

    quote! {
        let ::agdb::DbElement { id: __id, from: __from, to: __to, values: __values } = element;
        #take
        ::std::result::Result::Ok(Self {
            #(#fields),*
        })
    }
}

fn is_keyed(f: &syn::Field) -> bool {
    f.ident.as_ref().is_some_and(|name| name != DB_ID) && !is_skip_type(f) && !is_flatten_type(f)
}

fn impl_from_db_element(
    f: &syn::Field,
    slot: Option<TokenStream>,
    rest: TokenStream,
) -> Option<TokenStream> {
    let name = f.ident.as_ref()?;

    if name == DB_ID {
        if is_option_type(f) {
            return Some(quote! {
                #name: ::std::option::Option::Some(__id.into())
            });
        } else {
            return Some(quote! {
                #name: __id.into()
            });
        }
    }

    let str_name = field_name(f);
    let ty = &f.ty;

    if is_flatten_type(f) {
        let element =
            quote! { ::agdb::DbElement { id: __id, from: __from, to: __to, values: #rest } };

        if let Some(inner) = option_inner(ty) {
            return Some(quote! {
                #name: <#inner as ::agdb::DbType>::from_db_element(#element).ok()
            });
        }

        return Some(quote! {
            #name: <#ty as ::agdb::DbType>::from_db_element(#element)?
        });
    }

    if is_skip_type(f) {
        if is_option_type(f) {
            return Some(quote! {
                #name: None
            });
        }

        return Some(quote! {
            #name: <#ty as ::std::default::Default>::default()
        });
    }

    let convert = quote! {
        __value.try_into().map_err(|e| ::agdb::DbError::db(::agdb::DbErrorType::TypeError, format!("Failed to convert value of '{}': {}", #str_name, e)))?
    };

    if is_option_type(f) {
        return Some(quote! {
            #name: match #slot {
                ::std::option::Option::Some(__value) => ::std::option::Option::Some(#convert),
                ::std::option::Option::None => ::std::option::Option::None,
            }
        });
    }

    Some(quote! {
        #name: match #slot {
            ::std::option::Option::Some(__value) => #convert,
            ::std::option::Option::None => return ::std::result::Result::Err(::agdb::DbError::db(::agdb::DbErrorType::NotFound, format!("Key '{}' not found", #str_name))),
        }
    })
}

fn option_inner(ty: &syn::Type) -> Option<&syn::Type> {
    let syn::Type::Path(type_path) = ty else {
        return None;
    };

    type_path.path.segments.iter().find_map(|seg| {
        if seg.ident == "Option"
            && let syn::PathArguments::AngleBracketed(args) = &seg.arguments
            && let Some(syn::GenericArgument::Type(inner)) = args.args.first()
        {
            return Some(inner);
        }

        None
    })
}

fn impl_db_id(data: &syn::DataStruct) -> TokenStream {
    data.fields
        .iter()
        .find_map(|f| {
            if let Some(name) = &f.ident
                && name == DB_ID
            {
                if is_option_type(f) {
                    return Some(quote! {
                        if let ::std::option::Option::Some(id) = &self.db_id {
                            return ::std::option::Option::Some(id.clone().into());
                        } else {
                            return ::std::option::Option::None;
                        }
                    });
                } else {
                    return Some(quote! { Some(self.db_id.into()) });
                }
            }

            None
        })
        .unwrap_or(quote! {
            ::std::option::Option::None
        })
}

fn is_option_type(f: &syn::Field) -> bool {
    option_inner(&f.ty).is_some()
}

fn is_flatten_type(f: &syn::Field) -> bool {
    f.attrs
        .iter()
        .find(|attr| attr.path().is_ident(AGDB))
        .and_then(|attr| {
            let mut found = None;
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident(FLATTEN) {
                    found = Some(());
                };
                Ok(())
            });
            found
        })
        .is_some()
}

fn is_skip_type(f: &syn::Field) -> bool {
    f.attrs
        .iter()
        .find(|attr| attr.path().is_ident(AGDB))
        .and_then(|attr| {
            let mut found = None;
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident(SKIP) {
                    found = Some(());
                };
                Ok(())
            });
            found
        })
        .is_some()
}

fn field_name(f: &syn::Field) -> String {
    if let Some(attrs) = f.attrs.iter().find(|attr| attr.path().is_ident(AGDB)) {
        let mut name = None;
        let _ = attrs.parse_nested_meta(|meta| {
            if meta.path.is_ident(RENAME)
                && let Ok(lit_str) = meta.value()
                && let Ok(syn::Lit::Str(lit_str)) = lit_str.parse()
            {
                name = Some(lit_str.value());
            }
            Ok(())
        });
        if let Some(name) = name {
            return name;
        }
    }

    f.ident.as_ref().expect("named field").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::has_tokens;
    use syn::Field;
    use syn::parse::Parser;

    fn field(item: TokenStream) -> Field {
        Field::parse_named.parse2(item).unwrap()
    }

    fn data(item: TokenStream) -> syn::DataStruct {
        crate::tests::struct_data(item).1
    }

    fn assert_has(output: &TokenStream, fragments: Vec<TokenStream>) {
        for fragment in fragments {
            assert!(has_tokens(output, fragment.clone()), "{fragment}");
        }
    }

    fn assert_lacks(output: &TokenStream, fragments: Vec<TokenStream>) {
        for fragment in fragments {
            assert!(!has_tokens(output, fragment.clone()), "{fragment}");
        }
    }

    mod db_type_marker_derive {
        use super::*;

        #[test]
        fn db_type_marker_derive_should_implement_the_marker() {
            let output = db_type_marker_derive(quote! { struct Foo { a: i64 } });

            assert_eq!(
                output.to_string(),
                quote! { impl ::agdb::DbTypeMarker for Foo {} }.to_string()
            );
        }

        #[test]
        fn db_type_marker_derive_invalid_input_should_return_compile_error() {
            let output = db_type_marker_derive(quote! { fn });

            assert!(output.to_string().contains("compile_error"));
        }
    }

    mod db_type_derive {
        use super::*;

        #[test]
        fn db_type_derive_should_not_add_the_element_id() {
            let output = db_type_derive(quote! { struct Foo { a: i64 } });

            assert_has(&output, vec![quote! { impl ::agdb::DbType for Foo }]);
            assert_lacks(
                &output,
                vec![
                    quote! { fn db_element_id },
                    quote! { fields.push(("db_element_id".into(), ::std::option::Option::Some("Foo".into()))); },
                ],
            );
        }
    }

    mod db_element_derive {
        use super::*;

        #[test]
        fn db_element_derive_should_add_the_element_id() {
            let output = db_element_derive(quote! { struct Foo { a: i64 } });

            assert_has(
                &output,
                vec![
                    quote! { fn db_element_id() -> ::std::option::Option<::agdb::DbValue> { ::std::option::Option::Some("Foo".into()) } },
                    quote! { fields.push(("db_element_id".into(), ::std::option::Option::Some("Foo".into()))); },
                ],
            );
        }
    }

    mod derive_impl {
        use super::*;

        #[test]
        fn derive_impl_should_implement_db_type_and_the_conversions() {
            let output = derive_impl(quote! { struct Foo { a: i64 } }, false);

            assert_has(
                &output,
                vec![
                    quote! { impl ::agdb::DbType for Foo },
                    quote! { type ValueType = Foo; },
                    quote! { impl TryFrom<&::agdb::DbElement> for Foo },
                    quote! { impl TryFrom<agdb::QueryResult> for Foo },
                    quote! { keys.push("a".into()); },
                    quote! { fields.push(("a".into(), ::std::option::Option::Some(self.a.clone().into()))); },
                    quote! { ::agdb::DbError::db(::agdb::DbErrorType::NotFound, format!("Key '{}' not found", "a")) },
                ],
            );
        }

        #[test]
        fn derive_impl_option_field_should_read_all_keys() {
            let output = derive_impl(quote! { struct Foo { a: i64, b: Option<i64> } }, false);

            assert_has(
                &output,
                vec![
                    quote! { fn db_keys() -> ::std::vec::Vec<::agdb::DbValue> { Vec::new() } },
                    quote! { fields.push(("b".into(), self.b.as_ref().map(|value| value.clone().into()))); },
                ],
            );
        }

        #[test]
        fn derive_impl_only_option_db_id_should_still_list_the_keys() {
            let output = derive_impl(
                quote! { struct Foo { db_id: Option<agdb::DbId>, a: i64 } },
                false,
            );

            assert_has(
                &output,
                vec![
                    quote! { fn db_keys() -> ::std::vec::Vec<::agdb::DbValue> { let mut keys = vec![]; keys.push("a".into()); keys } },
                ],
            );
        }

        #[test]
        fn derive_impl_tuple_struct_should_have_no_keys_or_fields() {
            let output = derive_impl(quote! { struct Foo(i64); }, false);

            assert_has(
                &output,
                vec![
                    quote! { let mut keys = vec![]; keys },
                    quote! { Ok(Self {}) },
                ],
            );
        }

        #[test]
        fn derive_impl_db_id_should_be_exposed_as_the_query_id() {
            let optional = derive_impl(quote! { struct Foo { db_id: Option<DbId> } }, false);
            let plain = derive_impl(quote! { struct Foo { db_id: DbId } }, false);
            let missing = derive_impl(quote! { struct Foo { a: i64 } }, false);

            assert_has(
                &optional,
                vec![
                    quote! { if let ::std::option::Option::Some(id) = &self.db_id { return ::std::option::Option::Some(id.clone().into()); } else { return ::std::option::Option::None; } },
                    quote! { db_id: ::std::option::Option::Some(__id.into()) },
                ],
            );
            assert_has(
                &plain,
                vec![
                    quote! { Some(self.db_id.into()) },
                    quote! { db_id: __id.into() },
                ],
            );
            assert_has(
                &missing,
                vec![
                    quote! { fn db_id(&self) -> ::std::option::Option<::agdb::QueryId> { ::std::option::Option::None } },
                ],
            );
        }

        #[test]
        fn derive_impl_enum_should_return_compile_error() {
            let output = derive_impl(quote! { enum Foo { A } }, false);

            assert!(output.to_string().contains("Only structs are supported"));
        }

        #[test]
        fn derive_impl_invalid_input_should_return_compile_error() {
            let output = derive_impl(quote! { fn }, true);

            assert!(output.to_string().contains("compile_error"));
        }
    }

    mod to_db_values {
        use super::*;

        #[test]
        fn to_db_values_should_collect_the_fields_without_element_id() {
            let output = to_db_values(&data(quote! { struct Foo { a: i64 } }), None);

            assert_has(
                &output,
                vec![quote! { ::agdb::DbFields(fields).into_db_values() }],
            );
            assert_lacks(&output, vec![quote! { db_element_id }]);
        }

        #[test]
        fn to_db_values_should_append_the_element_id() {
            let name = syn::Ident::new("Foo", proc_macro2::Span::call_site());

            let output = to_db_values(&data(quote! { struct Foo { a: i64 } }), Some(name));

            assert_has(
                &output,
                vec![
                    quote! { fields.push(("db_element_id".into(), ::std::option::Option::Some("Foo".into()))); },
                ],
            );
        }
    }

    mod db_keys {
        use super::*;

        #[test]
        fn db_keys_should_list_the_stored_keys_only() {
            let output = db_keys(&data(quote! {
                struct Foo {
                    db_id: DbId,
                    a: i64,
                    #[agdb(skip)] b: i64,
                    #[agdb(rename = "c2")] c: i64,
                    #[agdb(flatten)] d: Bar,
                }
            }));

            assert_has(
                &output,
                vec![
                    quote! { keys.push("a".into()); },
                    quote! { keys.push("c2".into()); },
                    quote! { keys.extend(<Bar as ::agdb::DbType>::db_keys()); },
                ],
            );
            assert_lacks(
                &output,
                vec![quote! { "db_id" }, quote! { "b" }, quote! { "c" }],
            );
        }
    }

    mod impl_db_key {
        use super::*;

        #[test]
        fn impl_db_key_should_skip_db_id_skipped_and_unnamed_fields() {
            assert!(impl_db_key(&field(quote! { db_id: DbId })).is_none());
            assert!(impl_db_key(&field(quote! { #[agdb(skip)] a: i64 })).is_none());
            assert!(impl_db_key(&Field::parse_unnamed.parse2(quote! { i64 }).unwrap()).is_none());
        }

        #[test]
        fn impl_db_key_should_push_the_field_name_or_extend_with_the_flattened_keys() {
            let plain = impl_db_key(&field(quote! { a: i64 })).unwrap();
            let flat = impl_db_key(&field(quote! { #[agdb(flatten)] a: Bar })).unwrap();

            assert_eq!(
                plain.to_string(),
                quote! { keys.push("a".into()); }.to_string()
            );
            assert_eq!(
                flat.to_string(),
                quote! { keys.extend(<Bar as ::agdb::DbType>::db_keys()); }.to_string()
            );
        }
    }

    mod impl_to_db_value {
        use super::*;

        #[test]
        fn impl_to_db_value_should_skip_db_id_skipped_and_unnamed_fields() {
            assert!(impl_to_db_value(&field(quote! { db_id: DbId })).is_none());
            assert!(impl_to_db_value(&field(quote! { #[agdb(skip)] a: i64 })).is_none());
            assert!(
                impl_to_db_value(&Field::parse_unnamed.parse2(quote! { i64 }).unwrap()).is_none()
            );
        }

        #[test]
        fn impl_to_db_value_should_store_plain_and_optional_values() {
            let plain = impl_to_db_value(&field(quote! { #[agdb(rename = "k")] a: i64 })).unwrap();
            let optional = impl_to_db_value(&field(quote! { a: Option<i64> })).unwrap();

            assert_eq!(
                plain.to_string(),
                quote! { fields.push(("k".into(), ::std::option::Option::Some(self.a.clone().into()))); }
                    .to_string()
            );
            assert_eq!(
                optional.to_string(),
                quote! { fields.push(("a".into(), self.a.as_ref().map(|value| value.clone().into()))); }
                    .to_string()
            );
        }

        #[test]
        fn impl_to_db_value_flatten_should_merge_the_nested_values_without_element_id() {
            let plain = impl_to_db_value(&field(quote! { #[agdb(flatten)] a: Bar })).unwrap();
            let optional =
                impl_to_db_value(&field(quote! { #[agdb(flatten)] a: Option<Bar> })).unwrap();

            assert!(has_tokens(
                &plain,
                quote! { for kv in self.a.to_db_values() { if kv.key != db_element_id { fields.push((kv.key, ::std::option::Option::Some(kv.value))); } } }
            ));
            assert!(has_tokens(
                &optional,
                quote! { if let ::std::option::Option::Some(value) = &self.a { let db_element_id: ::agdb::DbValue = "db_element_id".into(); for kv in value.to_db_values() { if kv.key != db_element_id { fields.push((kv.key, ::std::option::Option::Some(kv.value))); } } } }
            ));
        }
    }

    mod from_db_element {
        use super::*;

        #[test]
        fn from_db_element_should_move_each_key_into_its_slot_once() {
            let output = from_db_element(&data(
                quote! { struct Foo { db_id: DbId, a: i64, #[agdb(rename = "a")] b: i64, c: Option<i64> } },
            ));

            assert_has(
                &output,
                vec![
                    quote! { let ::agdb::DbElement { id: __id, from: __from, to: __to, values: __values } = element; },
                    quote! { let mut __slot_0: ::std::option::Option<::agdb::DbValue> = ::std::option::Option::None; },
                    quote! { let mut __slot_1: ::std::option::Option<::agdb::DbValue> = ::std::option::Option::None; },
                    quote! { "a" => { if __slot_0.is_none() { __slot_0 = ::std::option::Option::Some(__value); } continue; } },
                    quote! { "c" => { if __slot_1.is_none() { __slot_1 = ::std::option::Option::Some(__value); } continue; } },
                    quote! { a: match __slot_0.clone() },
                    quote! { b: match __slot_0 },
                    quote! { c: match __slot_1 },
                ],
            );
            assert_lacks(
                &output,
                vec![
                    quote! { __rest },
                    quote! { b: match __slot_0.clone() },
                    quote! { c: match __slot_1.clone() },
                ],
            );
        }

        #[test]
        fn from_db_element_flatten_should_get_the_remaining_values() {
            let output = from_db_element(&data(
                quote! { struct Foo { a: i64, #[agdb(flatten)] b: Bar, #[agdb(flatten)] c: Option<Baz> } },
            ));

            assert_has(
                &output,
                vec![
                    quote! { let mut __rest: ::std::vec::Vec<::agdb::DbKeyValue> = ::std::vec::Vec::new(); },
                    quote! { __rest.push(::agdb::DbKeyValue { key: __key, value: __value }); },
                    quote! { "a" => { if __slot_0.is_none() { __slot_0 = ::std::option::Option::Some(__value.clone()); } } },
                    quote! { b: <Bar as ::agdb::DbType>::from_db_element(::agdb::DbElement { id: __id, from: __from, to: __to, values: __rest.clone() })? },
                    quote! { c: <Baz as ::agdb::DbType>::from_db_element(::agdb::DbElement { id: __id, from: __from, to: __to, values: __rest }).ok() },
                ],
            );
        }

        #[test]
        fn from_db_element_only_flatten_should_not_match_keys() {
            let output = from_db_element(&data(quote! { struct Foo { #[agdb(flatten)] b: Bar } }));

            assert_has(
                &output,
                vec![
                    quote! { for ::agdb::DbKeyValue { key: __key, value: __value } in __values { __rest.push(::agdb::DbKeyValue { key: __key, value: __value }); } },
                ],
            );
            assert_lacks(&output, vec![quote! { __slot_0 }, quote! { as_str }]);
        }

        #[test]
        fn from_db_element_without_values_should_not_read_them() {
            let output = from_db_element(&data(
                quote! { struct Foo { db_id: Option<DbId>, #[agdb(skip)] a: i64 } },
            ));

            assert_lacks(&output, vec![quote! { in __values }, quote! { __rest }]);
            assert_has(
                &output,
                vec![
                    quote! { ::std::result::Result::Ok(Self { db_id: ::std::option::Option::Some(__id.into()), a: <i64 as ::std::default::Default>::default() }) },
                ],
            );
        }
    }

    mod impl_from_db_element {
        use super::*;

        #[test]
        fn impl_from_db_element_should_skip_unnamed_fields() {
            let unnamed = Field::parse_unnamed.parse2(quote! { i64 }).unwrap();

            assert!(impl_from_db_element(&unnamed, None, quote! {}).is_none());
        }

        #[test]
        fn impl_from_db_element_should_read_db_id_from_the_element_id() {
            let optional =
                impl_from_db_element(&field(quote! { db_id: Option<DbId> }), None, quote! {})
                    .unwrap();
            let plain =
                impl_from_db_element(&field(quote! { db_id: DbId }), None, quote! {}).unwrap();

            assert_eq!(
                optional.to_string(),
                quote! { db_id: ::std::option::Option::Some(__id.into()) }.to_string()
            );
            assert_eq!(plain.to_string(), quote! { db_id: __id.into() }.to_string());
        }

        #[test]
        fn impl_from_db_element_should_require_plain_values_and_report_conversion_failures() {
            let output = impl_from_db_element(
                &field(quote! { #[agdb(rename = "k")] a: i64 }),
                Some(quote! { __slot_0 }),
                quote! {},
            )
            .unwrap();

            assert_has(
                &output,
                vec![
                    quote! { a: match __slot_0 },
                    quote! { ::std::option::Option::None => return ::std::result::Result::Err(::agdb::DbError::db(::agdb::DbErrorType::NotFound, format!("Key '{}' not found", "k"))) },
                    quote! { ::agdb::DbError::db(::agdb::DbErrorType::TypeError, format!("Failed to convert value of '{}': {}", "k", e)) },
                ],
            );
        }

        #[test]
        fn impl_from_db_element_option_should_default_to_none_and_report_conversion_failures() {
            let output = impl_from_db_element(
                &field(quote! { a: Option<i64> }),
                Some(quote! { __slot_0 }),
                quote! {},
            )
            .unwrap();

            assert_has(
                &output,
                vec![
                    quote! { ::std::option::Option::None => ::std::option::Option::None },
                    quote! { ::std::option::Option::Some(__value) => ::std::option::Option::Some },
                    quote! { ::agdb::DbError::db(::agdb::DbErrorType::TypeError, format!("Failed to convert value of '{}': {}", "a", e)) },
                ],
            );
        }

        #[test]
        fn impl_from_db_element_flatten_should_read_the_nested_type() {
            let plain = impl_from_db_element(
                &field(quote! { #[agdb(flatten)] a: Bar }),
                None,
                quote! { __rest },
            )
            .unwrap();
            let optional = impl_from_db_element(
                &field(quote! { #[agdb(flatten)] a: Option<Bar> }),
                None,
                quote! { __rest },
            )
            .unwrap();

            assert_eq!(
                plain.to_string(),
                quote! { a: <Bar as ::agdb::DbType>::from_db_element(::agdb::DbElement { id: __id, from: __from, to: __to, values: __rest })? }.to_string()
            );
            assert_eq!(
                optional.to_string(),
                quote! { a: <Bar as ::agdb::DbType>::from_db_element(::agdb::DbElement { id: __id, from: __from, to: __to, values: __rest }).ok() }.to_string()
            );
        }

        #[test]
        fn impl_from_db_element_skip_should_use_the_default() {
            let plain =
                impl_from_db_element(&field(quote! { #[agdb(skip)] a: i64 }), None, quote! {})
                    .unwrap();
            let optional = impl_from_db_element(
                &field(quote! { #[agdb(skip)] a: Option<i64> }),
                None,
                quote! {},
            )
            .unwrap();

            assert_eq!(
                plain.to_string(),
                quote! { a: <i64 as ::std::default::Default>::default() }.to_string()
            );
            assert_eq!(optional.to_string(), quote! { a: None }.to_string());
        }
    }

    mod impl_db_id {
        use super::*;

        #[test]
        fn impl_db_id_should_find_the_db_id_field_only_when_named() {
            let tuple = impl_db_id(&data(quote! { struct Foo(DbId); }));
            let other = impl_db_id(&data(quote! { struct Foo { a: i64, db_id: DbId } }));

            assert_eq!(
                tuple.to_string(),
                quote! { ::std::option::Option::None }.to_string()
            );
            assert_eq!(
                other.to_string(),
                quote! { Some(self.db_id.into()) }.to_string()
            );
        }
    }

    mod is_option_type {
        use super::*;

        #[test]
        fn is_option_type_should_match_option_paths_with_a_type_argument() {
            assert!(is_option_type(&field(quote! { a: Option<i64> })));
            assert!(is_option_type(&field(
                quote! { a: std::option::Option<i64> }
            )));
        }

        #[test]
        fn is_option_type_should_not_match_other_types() {
            assert!(!is_option_type(&field(quote! { a: i64 })));
            assert!(!is_option_type(&field(quote! { a: Vec<i64> })));
            assert!(!is_option_type(&field(quote! { a: Option })));
            assert!(!is_option_type(&field(quote! { a: Option<'a> })));
            assert!(!is_option_type(&field(quote! { a: [i64; 2] })));
        }
    }

    mod is_flatten_type {
        use super::*;

        #[test]
        fn is_flatten_type_should_match_the_agdb_flatten_attribute_only() {
            assert!(is_flatten_type(&field(quote! { #[agdb(flatten)] a: Bar })));
            assert!(!is_flatten_type(&field(quote! { a: Bar })));
            assert!(!is_flatten_type(&field(quote! { #[agdb(skip)] a: Bar })));
            assert!(!is_flatten_type(&field(
                quote! { #[other(flatten)] a: Bar }
            )));
        }
    }

    mod is_skip_type {
        use super::*;

        #[test]
        fn is_skip_type_should_match_the_agdb_skip_attribute_only() {
            assert!(is_skip_type(&field(quote! { #[agdb(skip)] a: Bar })));
            assert!(!is_skip_type(&field(quote! { a: Bar })));
            assert!(!is_skip_type(&field(quote! { #[agdb(flatten)] a: Bar })));
            assert!(!is_skip_type(&field(quote! { #[other(skip)] a: Bar })));
        }
    }

    mod field_name {
        use super::*;

        #[test]
        fn field_name_should_use_the_rename_or_the_identifier() {
            assert_eq!(
                field_name(&field(quote! { #[agdb(rename = "x")] a: i64 })),
                "x"
            );
            assert_eq!(field_name(&field(quote! { a: i64 })), "a");
            assert_eq!(field_name(&field(quote! { #[agdb(skip)] a: i64 })), "a");
            assert_eq!(
                field_name(&field(quote! { #[other(rename = "x")] a: i64 })),
                "a"
            );
        }

        #[test]
        fn field_name_invalid_rename_should_use_the_identifier() {
            assert_eq!(field_name(&field(quote! { #[agdb(rename)] a: i64 })), "a");
            assert_eq!(
                field_name(&field(quote! { #[agdb(rename = 5)] a: i64 })),
                "a"
            );
        }

        #[test]
        #[should_panic(expected = "named field")]
        fn field_name_unnamed_field_should_panic() {
            field_name(&Field::parse_unnamed.parse2(quote! { i64 }).unwrap());
        }
    }
}
