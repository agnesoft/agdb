use proc_macro2::TokenStream;
use quote::quote;

pub fn user_db_value_derive(item: TokenStream) -> TokenStream {
    let input = match crate::parse_derive(item) {
        Ok(input) => input,
        Err(error) => return error,
    };
    let name = input.ident;
    let generics = input.generics;
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    quote! {
        impl #impl_generics ::std::convert::From<#name #ty_generics> for ::agdb::DbValue #where_clause {
            fn from(value: #name #ty_generics) -> Self {
                ::agdb::DbValue::Bytes(::agdb::AgdbSerialize::serialize(&value))
            }
        }

        impl #impl_generics ::std::convert::From<&#name #ty_generics> for ::agdb::DbValue #where_clause {
            fn from(value: &#name #ty_generics) -> Self {
                ::agdb::DbValue::Bytes(::agdb::AgdbSerialize::serialize(value))
            }
        }

        impl #impl_generics ::std::convert::TryFrom<::agdb::DbValue> for #name #ty_generics #where_clause {
            type Error = ::agdb::DbError;

            fn try_from(value: ::agdb::DbValue) -> ::std::result::Result<Self, Self::Error> {
                <#name #ty_generics as ::agdb::AgdbSerialize>::deserialize(value.bytes()?)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::has_tokens;

    mod user_db_value_derive {
        use super::*;

        #[test]
        fn user_db_value_derive_should_convert_to_and_from_bytes() {
            let output = user_db_value_derive(quote! { struct Foo { a: i64 } });

            for expected in [
                quote! { impl ::std::convert::From<Foo> for ::agdb::DbValue },
                quote! { impl ::std::convert::From<&Foo> for ::agdb::DbValue },
                quote! { impl ::std::convert::TryFrom<::agdb::DbValue> for Foo },
                quote! { ::agdb::DbValue::Bytes(::agdb::AgdbSerialize::serialize(&value)) },
                quote! { ::agdb::DbValue::Bytes(::agdb::AgdbSerialize::serialize(value)) },
                quote! { <Foo as ::agdb::AgdbSerialize>::deserialize(value.bytes()?) },
            ] {
                assert!(has_tokens(&output, expected.clone()), "{expected}");
            }
        }

        #[test]
        fn user_db_value_derive_should_keep_generics_and_where_clause() {
            let output =
                user_db_value_derive(quote! { struct Foo<T: Clone> where T: Default { a: T } });

            for expected in [
                quote! { impl<T: Clone> ::std::convert::From<Foo<T> > for ::agdb::DbValue where T: Default },
                quote! { impl<T: Clone> ::std::convert::TryFrom<::agdb::DbValue> for Foo<T> where T: Default },
                quote! { <Foo<T> as ::agdb::AgdbSerialize>::deserialize(value.bytes()?) },
            ] {
                assert!(has_tokens(&output, expected.clone()), "{expected}");
            }
        }

        #[test]
        fn user_db_value_derive_should_support_enums() {
            let output = user_db_value_derive(quote! { enum Foo { A, B } });

            assert!(has_tokens(
                &output,
                quote! { impl ::std::convert::From<Foo> for ::agdb::DbValue }
            ));
        }

        #[test]
        fn user_db_value_derive_invalid_input_should_return_compile_error() {
            let output = user_db_value_derive(quote! { fn });

            assert!(output.to_string().contains("compile_error"));
        }
    }
}
