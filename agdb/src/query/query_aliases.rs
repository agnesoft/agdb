/// Wrapper around `Vec<String>` to provide
/// several convenient conversions for the
/// [`QueryBuilder`].
pub struct QueryAliases(pub Vec<String>);

impl<T: Into<String>> From<Vec<T>> for QueryAliases {
    fn from(value: Vec<T>) -> Self {
        QueryAliases(value.into_iter().map(|v| v.into()).collect())
    }
}

impl<T: Into<String> + Clone> From<&Vec<T>> for QueryAliases {
    fn from(value: &Vec<T>) -> Self {
        value.as_slice().into()
    }
}

impl<T: Into<String> + Clone> From<&[T]> for QueryAliases {
    fn from(value: &[T]) -> Self {
        QueryAliases(value.iter().map(|v| v.clone().into()).collect())
    }
}

impl<T: Into<String>, const N: usize> From<[T; N]> for QueryAliases {
    fn from(value: [T; N]) -> Self {
        QueryAliases(value.into_iter().map(|v| v.into()).collect())
    }
}

impl From<&str> for QueryAliases {
    fn from(value: &str) -> Self {
        QueryAliases(vec![value.to_string()])
    }
}

impl From<String> for QueryAliases {
    fn from(value: String) -> Self {
        QueryAliases(vec![value])
    }
}

impl From<&String> for QueryAliases {
    fn from(value: &String) -> Self {
        QueryAliases(vec![value.clone()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod query_aliases {
        use super::*;

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_collections_should_convert_each_alias() {
                    let expected = vec!["a".to_string(), "b".to_string()];

                    assert_eq!(
                        QueryAliases::from(vec!["a".to_string(), "b".to_string()]).0,
                        expected
                    );
                    assert_eq!(QueryAliases::from(&vec!["a", "b"]).0, expected);
                    assert_eq!(QueryAliases::from(["a", "b"]).0, expected);
                    assert_eq!(QueryAliases::from(["a", "b"].as_slice()).0, expected);
                }

                #[test]
                fn from_empty_collections_should_be_empty() {
                    let empty: [&str; 0] = [];

                    assert!(QueryAliases::from(empty).0.is_empty());
                    assert!(QueryAliases::from(Vec::<String>::new()).0.is_empty());
                    assert!(QueryAliases::from(empty.as_slice()).0.is_empty());
                }

                #[test]
                fn from_single_should_make_one_alias() {
                    let expected = vec!["a".to_string()];

                    assert_eq!(QueryAliases::from("a").0, expected);
                    assert_eq!(QueryAliases::from("a".to_string()).0, expected);
                    assert_eq!(QueryAliases::from(&"a".to_string()).0, expected);
                }
            }
        }
    }
}
