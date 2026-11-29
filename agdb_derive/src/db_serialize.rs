use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DataEnum;
use syn::Generics;
use syn::Ident;
use syn::Index;
use syn::Type;

pub fn db_serialize(item: TokenStream) -> TokenStream {
    let input = match crate::parse_derive(item) {
        Ok(input) => input,
        Err(error) => return error,
    };
    let name = input.ident;
    let generics = with_serialize_bounds(input.generics);

    if let syn::Data::Struct(data) = input.data {
        let fields_types = data
            .fields
            .iter()
            .map(|f| (f.ident.as_ref(), &f.ty))
            .collect::<Vec<(Option<&Ident>, &Type)>>();

        if fields_types.is_empty() || fields_types[0].0.is_some() {
            serialize_struct(name, &generics, fields_types)
        } else {
            serialize_tuple(name, &generics, fields_types)
        }
    } else if let syn::Data::Enum(data) = input.data {
        serialize_enum(name, &generics, data)
    } else {
        crate::compile_error(&name, "Only structs and enums are supported")
    }
}

// WHY: every type parameter must itself be serializable, like serde's derive.
fn with_serialize_bounds(mut generics: Generics) -> Generics {
    let params = generics
        .type_params()
        .map(|param| param.ident.clone())
        .collect::<Vec<_>>();
    let where_clause = generics.make_where_clause();

    for param in params {
        where_clause
            .predicates
            .push(syn::parse_quote! { #param: ::agdb::AgdbSerialize });
    }

    generics
}

fn serialize_enum(name: Ident, generics: &Generics, enum_data: DataEnum) -> TokenStream {
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let sizes = enum_data.variants.iter().map(|variant| {
        let variant_name = &variant.ident;

        if variant.fields.is_empty() {
            quote! { #name::#variant_name => {} }
        } else {
            let mut named = false;
            let names = variant
                .fields
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    if let Some(i) = &field.ident {
                        named = true;
                        i.clone()
                    } else {
                        format_ident!("__{}", index)
                    }
                })
                .collect::<Vec<_>>();

            if named {
                quote! { #name::#variant_name { #(#names),* } => { #(size += ::agdb::AgdbSerialize::serialized_size(#names);)* } }
            } else {
                quote! { #name::#variant_name(#(#names),*) => { #(size += ::agdb::AgdbSerialize::serialized_size(#names);)* } }
            }
        }
    });
    let serializers = enum_data.variants.iter().enumerate().map(|(index, variant)| {
        let variant_name = &variant.ident;
        let variant_index = index as u8;

        if variant.fields.is_empty() {
            quote! { #name::#variant_name => { __buffer.push(#variant_index); } }
        } else {
            let mut named = false;
            let names = variant
                .fields
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    if let Some(ident) = &field.ident {
                        named = true;
                        ident.clone()
                    } else {
                        format_ident!("__{}", index)
                    }
                })
                .collect::<Vec<_>>();

            if named {
                quote! { #name::#variant_name { #(#names),* } => { __buffer.push(#variant_index); #(__buffer.extend(::agdb::AgdbSerialize::serialize(#names));)* } }
            } else {
                quote! { #name::#variant_name(#(#names),*) => { __buffer.push(#variant_index); #(__buffer.extend(::agdb::AgdbSerialize::serialize(#names));)* } }
            }
        }
    });
    let deserializers = enum_data.variants.iter().enumerate().map(|(index, variant)| {
        let variant_index = index as u8;
        let variant_name = &variant.ident;

        if variant.fields.is_empty() {
            quote! { ::std::option::Option::Some(#variant_index) => { ::std::result::Result::Ok(#name::#variant_name) } }
        } else {
            let mut named = true;
            let fields = variant
                .fields
                .iter()
                .map(|field| {
                    let ty = &field.ty;
                    if let Some(ident) = &field.ident {
                        quote! { #ident: { let #ident = <#ty as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?; __offset += ::agdb::AgdbSerialize::serialized_size(&#ident); #ident } }
                    } else {
                        named = false;
                        quote! { { let v = <#ty as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?; __offset += ::agdb::AgdbSerialize::serialized_size(&v); v } }
                    }
                })
                .collect::<Vec<_>>();

            if named {
                quote! { ::std::option::Option::Some(#variant_index) => { let mut __offset = 1_u64; ::std::result::Result::Ok(#name::#variant_name { #(#fields),* } ) } }
            } else {
                quote! { ::std::option::Option::Some(#variant_index) => { let mut __offset = 1_u64; ::std::result::Result::Ok(#name::#variant_name( #(#fields),* )) } }
            }
        }
    });

    quote! {
        impl #impl_generics ::agdb::AgdbSerialize for #name #ty_generics #where_clause {
            fn serialized_size(&self) -> u64 {
                let mut size = 1_u64;
                match self {
                    #(
                        #sizes
                    )*
                }
                size
            }

            fn serialize(&self) -> ::std::vec::Vec<u8> {
                let mut __buffer = ::std::vec::Vec::with_capacity(::agdb::AgdbSerialize::serialized_size(self) as usize);
                match self {
                    #(
                        #serializers
                    )*
                }
                __buffer
            }

            fn deserialize(buffer: &[u8]) -> ::std::result::Result<Self, ::agdb::DbError> {
                match buffer.first() {
                    #(
                        #deserializers
                    ),*
                    _ => ::std::result::Result::Err(::agdb::DbError::db(::agdb::DbErrorType::TypeError, "Invalid enum variant"))
                }

            }
        }
    }
}

fn serialize_tuple(
    name: Ident,
    generics: &Generics,
    fields_types: Vec<(Option<&Ident>, &Type)>,
) -> TokenStream {
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let names = fields_types
        .iter()
        .enumerate()
        .map(|(index, (_name, _ty))| format_ident!("__{}", index));
    let sizes = fields_types
        .iter()
        .enumerate()
        .map(|(index, (_name, _ty))| {
            let num = Index::from(index);
            quote! {
                size += ::agdb::AgdbSerialize::serialized_size(&self.#num);
            }
        });
    let serializers = fields_types
        .iter()
        .enumerate()
        .map(|(index, (_name, _ty))| {
            let num = Index::from(index);
            quote! {
                __buffer.extend(::agdb::AgdbSerialize::serialize(&self.#num));
            }
        });
    let deserializers = fields_types.iter().enumerate().map(|(index, (_name, ty))| {
        let name = format_ident!("__{}", index);
        quote! {
            let #name = <#ty as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?;
            __offset += ::agdb::AgdbSerialize::serialized_size(&#name);
        }
    });

    quote! {
        impl #impl_generics ::agdb::AgdbSerialize for #name #ty_generics #where_clause {
            fn serialized_size(&self) -> u64 {
                let mut size = 0;
                #(
                    #sizes
                )*
                size
            }

            fn serialize(&self) -> ::std::vec::Vec<u8> {
                let mut __buffer = ::std::vec::Vec::with_capacity(::agdb::AgdbSerialize::serialized_size(self) as usize);
                #(
                    #serializers
                )*
                __buffer
            }

            fn deserialize(buffer: &[u8]) -> ::std::result::Result<Self, ::agdb::DbError> {
                let mut __offset = 0;
                #(
                   #deserializers
                )*
                ::std::result::Result::Ok(Self(
                    #(
                        #names
                    ),*
                ))
            }
        }
    }
}

fn serialize_struct(
    name: Ident,
    generics: &Generics,
    fields_types: Vec<(Option<&Ident>, &Type)>,
) -> TokenStream {
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let names = fields_types.iter().map(|(name, _ty)| name.unwrap());
    let sizes = fields_types.iter().map(|(name, _ty)| {
        let name = name.unwrap();
        quote! {
            size += ::agdb::AgdbSerialize::serialized_size(&self.#name);
        }
    });
    let serializers = fields_types.iter().map(|(name, _ty)| {
        let name = name.unwrap();
        quote! {
            __buffer.extend(::agdb::AgdbSerialize::serialize(&self.#name));
        }
    });
    let deserializers = fields_types.iter().map(|(name, ty)| {
        let name = name.unwrap();
        quote! {
            let #name = <#ty as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?;
            __offset += ::agdb::AgdbSerialize::serialized_size(&#name);
        }
    });

    quote! {
        impl #impl_generics ::agdb::AgdbSerialize for #name #ty_generics #where_clause {
            fn serialized_size(&self) -> u64 {
                let mut size = 0;
                #(
                    #sizes
                )*
                size
            }

            fn serialize(&self) -> ::std::vec::Vec<u8> {
                let mut __buffer = ::std::vec::Vec::with_capacity(::agdb::AgdbSerialize::serialized_size(self) as usize);
                #(
                    #serializers
                )*
                __buffer
            }

            fn deserialize(buffer: &[u8]) -> ::std::result::Result<Self, ::agdb::DbError> {
                let mut __offset = 0;
                #(
                   #deserializers
                )*
                ::std::result::Result::Ok(Self {
                    #(
                        #names
                    ),*
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::has_tokens;
    use syn::DeriveInput;

    fn generics_of(item: TokenStream) -> Generics {
        syn::parse2::<DeriveInput>(item).unwrap().generics
    }

    fn assert_has(output: &TokenStream, fragments: Vec<TokenStream>) {
        for fragment in fragments {
            assert!(has_tokens(output, fragment.clone()), "{fragment}");
        }
    }

    mod db_serialize {
        use super::*;

        #[test]
        fn db_serialize_named_struct_should_serialize_fields_in_order() {
            let output = db_serialize(quote! { struct Foo { a: i64, b: String } });

            assert_has(
                &output,
                vec![
                    quote! { impl ::agdb::AgdbSerialize for Foo },
                    quote! { size += ::agdb::AgdbSerialize::serialized_size(&self.a); },
                    quote! { size += ::agdb::AgdbSerialize::serialized_size(&self.b); },
                    quote! { __buffer.extend(::agdb::AgdbSerialize::serialize(&self.a)); },
                    quote! { __buffer.extend(::agdb::AgdbSerialize::serialize(&self.b)); },
                    quote! { let a = <i64 as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?; },
                    quote! { let b = <String as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?; },
                    quote! { ::std::result::Result::Ok(Self { a, b }) },
                ],
            );
        }

        #[test]
        fn db_serialize_empty_and_unit_structs_should_have_no_fields() {
            for item in [quote! { struct Foo {} }, quote! { struct Foo; }] {
                let output = db_serialize(item);

                assert_has(
                    &output,
                    vec![
                        quote! { impl ::agdb::AgdbSerialize for Foo },
                        quote! { ::std::result::Result::Ok(Self {}) },
                    ],
                );
            }
        }

        #[test]
        fn db_serialize_tuple_struct_should_serialize_by_position() {
            let output = db_serialize(quote! { struct Foo(i64, String); });

            assert_has(
                &output,
                vec![
                    quote! { size += ::agdb::AgdbSerialize::serialized_size(&self.0); },
                    quote! { size += ::agdb::AgdbSerialize::serialized_size(&self.1); },
                    quote! { __buffer.extend(::agdb::AgdbSerialize::serialize(&self.1)); },
                    quote! { let __0 = <i64 as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?; },
                    quote! { let __1 = <String as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?; },
                    quote! { ::std::result::Result::Ok(Self(__0, __1)) },
                ],
            );
        }

        #[test]
        fn db_serialize_enum_should_serialize_the_variant_index_first() {
            let output = db_serialize(quote! { enum Foo { A, B(i64), C { x: u64 } } });

            assert_has(
                &output,
                vec![
                    quote! { impl ::agdb::AgdbSerialize for Foo },
                    quote! { Foo::A => { __buffer.push(0u8); } },
                    quote! { Foo::B(__0) => { __buffer.push(1u8); __buffer.extend(::agdb::AgdbSerialize::serialize(__0)); } },
                    quote! { Foo::C { x } => { __buffer.push(2u8); __buffer.extend(::agdb::AgdbSerialize::serialize(x)); } },
                ],
            );
        }

        #[test]
        fn db_serialize_union_should_return_compile_error() {
            let output = db_serialize(quote! { union Foo { a: u32, b: f32 } });

            assert!(
                output
                    .to_string()
                    .contains("Only structs and enums are supported")
            );
        }

        #[test]
        fn db_serialize_invalid_input_should_return_compile_error() {
            let output = db_serialize(quote! { fn });

            assert!(output.to_string().contains("compile_error"));
        }
    }

    mod with_serialize_bounds {
        use super::*;

        #[test]
        fn with_serialize_bounds_should_bound_every_type_parameter() {
            let generics =
                with_serialize_bounds(generics_of(quote! { struct Foo<A, B> { a: A, b: B } }));
            let (_, _, where_clause) = generics.split_for_impl();
            let text = quote! { #where_clause }.to_string();

            assert!(text.contains("A : :: agdb :: AgdbSerialize"));
            assert!(text.contains("B : :: agdb :: AgdbSerialize"));
        }

        #[test]
        fn with_serialize_bounds_should_keep_the_existing_where_clause() {
            let generics = with_serialize_bounds(generics_of(
                quote! { struct Foo<A> where A: Clone { a: A } },
            ));
            let (_, _, where_clause) = generics.split_for_impl();
            let text = quote! { #where_clause }.to_string();

            assert!(text.contains("A : Clone"));
            assert!(text.contains("A : :: agdb :: AgdbSerialize"));
        }

        #[test]
        fn with_serialize_bounds_without_type_parameters_should_add_nothing() {
            let generics = with_serialize_bounds(generics_of(
                quote! { struct Foo<'a, const N: usize> { a: &'a [u8; N] } },
            ));

            assert!(
                generics
                    .where_clause
                    .is_none_or(|w| w.predicates.is_empty())
            );
        }
    }

    mod serialize_enum {
        use super::*;

        fn data(item: TokenStream) -> (Ident, Generics, DataEnum) {
            let (input, data) = crate::tests::enum_data(item);

            (input.ident, input.generics, data)
        }

        #[test]
        fn serialize_enum_should_deserialize_every_variant_kind() {
            let (name, generics, data) =
                data(quote! { enum Foo { A, B(i64, u64), C { x: u64, y: String } } });

            let output = serialize_enum(name, &generics, data);

            assert_has(
                &output,
                vec![
                    quote! { ::std::option::Option::Some(0u8) => { ::std::result::Result::Ok(Foo::A) } },
                    quote! { ::std::option::Option::Some(1u8) => { let mut __offset = 1_u64; ::std::result::Result::Ok(Foo::B( { let v = <i64 as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?; __offset += ::agdb::AgdbSerialize::serialized_size(&v); v }, { let v = <u64 as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?; __offset += ::agdb::AgdbSerialize::serialized_size(&v); v } )) } },
                    quote! { ::std::option::Option::Some(2u8) => { let mut __offset = 1_u64; ::std::result::Result::Ok(Foo::C { x: { let x = <u64 as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?; __offset += ::agdb::AgdbSerialize::serialized_size(&x); x }, y: { let y = <String as ::agdb::AgdbSerialize>::deserialize(&buffer[__offset as usize..])?; __offset += ::agdb::AgdbSerialize::serialized_size(&y); y } } ) } },
                    quote! { _ => ::std::result::Result::Err(::agdb::DbError::db(::agdb::DbErrorType::TypeError, "Invalid enum variant")) },
                ],
            );
        }

        #[test]
        fn serialize_enum_should_size_every_variant_kind() {
            let (name, generics, data) = data(quote! { enum Foo { A, B(i64), C { x: u64 } } });

            let output = serialize_enum(name, &generics, data);

            assert_has(
                &output,
                vec![
                    quote! { Foo::A => {} },
                    quote! { Foo::B(__0) => { size += ::agdb::AgdbSerialize::serialized_size(__0); } },
                    quote! { Foo::C { x } => { size += ::agdb::AgdbSerialize::serialized_size(x); } },
                ],
            );
        }

        #[test]
        fn serialize_enum_should_keep_generics_and_where_clause() {
            let (name, generics, data) =
                data(quote! { enum Foo<T: Clone> where T: Default { A(T) } });

            let output = serialize_enum(name, &generics, data);

            assert!(has_tokens(
                &output,
                quote! { impl<T: Clone> ::agdb::AgdbSerialize for Foo<T> where T: Default }
            ));
        }
    }

    mod serialize_tuple {
        use super::*;

        #[test]
        fn serialize_tuple_should_keep_generics_and_where_clause() {
            let (input, data) =
                crate::tests::struct_data(quote! { struct Foo<T>(T) where T: Default; });
            let fields = data
                .fields
                .iter()
                .map(|f| (f.ident.as_ref(), &f.ty))
                .collect();

            let output = serialize_tuple(input.ident, &input.generics, fields);

            assert!(has_tokens(
                &output,
                quote! { impl<T> ::agdb::AgdbSerialize for Foo<T> where T: Default }
            ));
        }
    }

    mod serialize_struct {
        use super::*;

        #[test]
        fn serialize_struct_should_keep_generics_and_where_clause() {
            let (input, data) =
                crate::tests::struct_data(quote! { struct Foo<T> where T: Default { a: T } });
            let fields = data
                .fields
                .iter()
                .map(|f| (f.ident.as_ref(), &f.ty))
                .collect();

            let output = serialize_struct(input.ident, &input.generics, fields);

            assert!(has_tokens(
                &output,
                quote! { impl<T> ::agdb::AgdbSerialize for Foo<T> where T: Default }
            ));
        }
    }
}
