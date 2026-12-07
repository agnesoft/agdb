use std::array::TryFromSliceError;
use std::error::Error;
use std::fmt::Debug;
use std::fmt::Display;
use std::fmt::Formatter;
use std::fmt::Result as FMTResult;
use std::io::Error as IOError;
use std::num::TryFromIntError;
use std::ops::Deref;
use std::ops::DerefMut;
use std::panic::Location;
use std::string::FromUtf8Error;
use std::sync::PoisonError;

/// Classification of what went wrong in the database operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbErrorType {
    /// Failed to create a new database file or structure.
    DbCreate,
    /// An internal index was invalid or corrupted.
    InvalidIndex,
    /// The requested operation is not permitted.
    NotAllowed,
    /// Not enough data was available to complete deserialization.
    NotEnoughData,
    /// The requested element, alias, or key was not found.
    NotFound,
    /// An index was outside the valid range.
    OutOfBounds,
    /// A lock was poisoned by a panicked thread.
    Poisoned,
    /// The storage ran out of space.
    StorageFull,
    /// A type conversion or mismatch error.
    TypeError,
}

/// Subsystem that produced the error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbErrorCategory {
    /// Internal collection layer (vectors, maps).
    Collections,
    /// Core database engine.
    Db,
    /// Graph structure layer (nodes, edges).
    Graph,
    /// Query execution layer.
    Query,
    /// Serialization / deserialization layer.
    Serialization,
    /// Persistent storage layer (files, WAL).
    Storage,
}

/// Universal `agdb` database error. It represents
/// any error caused by the database processing such as
/// loading a database, running queries, writing data etc.
/// Its [`DbErrorDetails`] are boxed to keep the error (and
/// every `Result` carrying it) one pointer in size. They are
/// accessible directly, e.g. `error.ty` or `error.description`.
#[derive(Clone, PartialEq)]
pub struct DbError(Box<DbErrorDetails>);

/// The details of a [`DbError`].
#[derive(Clone, Debug)]
pub struct DbErrorDetails {
    /// Error description
    pub description: String,

    /// Error category, e.g. graph, db, storage etc.
    pub category: DbErrorCategory,

    /// Error type, e.g. not found, not enough data etc.
    pub ty: DbErrorType,

    /// Optional error that caused this error
    pub cause: Option<DbError>,

    /// Location where the error originated in the sources
    pub source_location: Location<'static>,
}

impl DbError {
    /// Creates an error with an explicit category and type.
    #[track_caller]
    pub fn new(category: DbErrorCategory, ty: DbErrorType, description: impl Into<String>) -> Self {
        DbError(Box::new(DbErrorDetails {
            description: description.into(),
            category,
            ty,
            cause: None,
            source_location: *Location::caller(),
        }))
    }

    /// Shorthand for [`DbErrorCategory::Collections`].
    #[track_caller]
    pub fn collections(ty: DbErrorType, description: impl Into<String>) -> Self {
        Self::new(DbErrorCategory::Collections, ty, description)
    }

    /// Shorthand for [`DbErrorCategory::Db`].
    #[track_caller]
    pub fn db(ty: DbErrorType, description: impl Into<String>) -> Self {
        Self::new(DbErrorCategory::Db, ty, description)
    }

    /// Shorthand for [`DbErrorCategory::Graph`].
    #[track_caller]
    pub fn graph(ty: DbErrorType, description: impl Into<String>) -> Self {
        Self::new(DbErrorCategory::Graph, ty, description)
    }

    /// Shorthand for [`DbErrorCategory::Query`].
    #[track_caller]
    pub fn query(ty: DbErrorType, description: impl Into<String>) -> Self {
        Self::new(DbErrorCategory::Query, ty, description)
    }

    /// Shorthand for [`DbErrorCategory::Serialization`].
    #[track_caller]
    pub fn serialization(ty: DbErrorType, description: impl Into<String>) -> Self {
        Self::new(DbErrorCategory::Serialization, ty, description)
    }

    /// Shorthand for [`DbErrorCategory::Storage`].
    #[track_caller]
    pub fn storage(ty: DbErrorType, description: impl Into<String>) -> Self {
        Self::new(DbErrorCategory::Storage, ty, description)
    }

    /// Unboxes the [`DbErrorDetails`] to take their fields.
    pub fn into_details(self) -> DbErrorDetails {
        *self.0
    }

    /// Sets the `cause` of this error to `error`.
    pub fn caused_by(mut self, error: Self) -> Self {
        self.cause = Some(error);

        self
    }
}

impl Display for DbErrorType {
    fn fmt(&self, f: &mut Formatter<'_>) -> FMTResult {
        match self {
            DbErrorType::DbCreate => write!(f, "DbCreate"),
            DbErrorType::InvalidIndex => write!(f, "InvalidIndex"),
            DbErrorType::NotEnoughData => write!(f, "NotEnoughData"),
            DbErrorType::NotFound => write!(f, "NotFound"),
            DbErrorType::OutOfBounds => write!(f, "OutOfBounds"),
            DbErrorType::Poisoned => write!(f, "Poisoned"),
            DbErrorType::StorageFull => write!(f, "StorageFull"),
            DbErrorType::NotAllowed => write!(f, "NotAllowed"),
            DbErrorType::TypeError => write!(f, "TypeError"),
        }
    }
}

impl Display for DbErrorCategory {
    fn fmt(&self, f: &mut Formatter<'_>) -> FMTResult {
        match self {
            DbErrorCategory::Collections => write!(f, "Collections"),
            DbErrorCategory::Db => write!(f, "Db"),
            DbErrorCategory::Graph => write!(f, "Graph"),
            DbErrorCategory::Query => write!(f, "Query"),
            DbErrorCategory::Serialization => write!(f, "Serialization"),
            DbErrorCategory::Storage => write!(f, "Storage"),
        }
    }
}

impl Deref for DbError {
    type Target = DbErrorDetails;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for DbError {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Debug for DbError {
    fn fmt(&self, f: &mut Formatter<'_>) -> FMTResult {
        f.debug_struct("DbError")
            .field("description", &self.description)
            .field("category", &self.category)
            .field("ty", &self.ty)
            .field("cause", &self.cause)
            .field("source_location", &self.source_location)
            .finish()
    }
}

impl Display for DbError {
    fn fmt(&self, f: &mut Formatter<'_>) -> FMTResult {
        let location = self.source_location.to_string().replace('\\', "/");
        if let Some(cause) = &self.cause {
            write!(
                f,
                "[{}:{}] {} (at {})\ncaused by\n  {}",
                self.category, self.ty, self.description, location, cause
            )
        } else {
            write!(
                f,
                "[{}:{}] {} (at {})",
                self.category, self.ty, self.description, location
            )
        }
    }
}

impl Error for DbError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause
            .as_ref()
            .map(|cause| cause as &(dyn Error + 'static))
    }
}

impl<T> From<PoisonError<T>> for DbError {
    #[track_caller]
    fn from(value: PoisonError<T>) -> Self {
        DbError::db(DbErrorType::Poisoned, value.to_string())
    }
}

impl From<IOError> for DbError {
    #[track_caller]
    fn from(error: IOError) -> Self {
        DbError::storage(io_type(Some(&error)), error.to_string())
    }
}

impl From<agplatform::Error> for DbError {
    #[track_caller]
    fn from(error: agplatform::Error) -> Self {
        DbError::storage(io_type(error.source_as()), error.to_string())
    }
}

fn io_type(error: Option<&IOError>) -> DbErrorType {
    match error.map(IOError::kind) {
        Some(std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded) => {
            DbErrorType::StorageFull
        }
        _ => DbErrorType::TypeError,
    }
}

impl From<FromUtf8Error> for DbError {
    #[track_caller]
    fn from(error: FromUtf8Error) -> Self {
        DbError::db(DbErrorType::TypeError, error.to_string())
    }
}

impl From<TryFromSliceError> for DbError {
    #[track_caller]
    fn from(error: TryFromSliceError) -> Self {
        DbError::db(DbErrorType::NotEnoughData, error.to_string())
    }
}

impl From<TryFromIntError> for DbError {
    #[track_caller]
    fn from(error: TryFromIntError) -> Self {
        DbError::db(DbErrorType::TypeError, error.to_string())
    }
}

impl PartialEq for DbErrorDetails {
    fn eq(&self, other: &Self) -> bool {
        self.description == other.description
            && self.category == other.category
            && self.ty == other.ty
            && self.cause == other.cause
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    const TYPES: [(DbErrorType, &str); 9] = [
        (DbErrorType::DbCreate, "DbCreate"),
        (DbErrorType::InvalidIndex, "InvalidIndex"),
        (DbErrorType::NotAllowed, "NotAllowed"),
        (DbErrorType::NotEnoughData, "NotEnoughData"),
        (DbErrorType::NotFound, "NotFound"),
        (DbErrorType::OutOfBounds, "OutOfBounds"),
        (DbErrorType::Poisoned, "Poisoned"),
        (DbErrorType::StorageFull, "StorageFull"),
        (DbErrorType::TypeError, "TypeError"),
    ];

    const CATEGORIES: [(DbErrorCategory, &str); 6] = [
        (DbErrorCategory::Collections, "Collections"),
        (DbErrorCategory::Db, "Db"),
        (DbErrorCategory::Graph, "Graph"),
        (DbErrorCategory::Query, "Query"),
        (DbErrorCategory::Serialization, "Serialization"),
        (DbErrorCategory::Storage, "Storage"),
    ];

    fn location_text(error: &DbError) -> String {
        format!(
            "{}:{}:{}",
            error.source_location.file().replace('\\', "/"),
            error.source_location.line(),
            error.source_location.column()
        )
    }

    fn assert_send_sync<T: Send + Sync + 'static>() {}

    mod db_error_type {
        use super::*;

        #[test]
        fn db_error_type_debug_should_print_variant_name() {
            for (ty, name) in TYPES {
                assert_eq!(format!("{ty:?}"), name);
            }
        }

        #[test]
        fn db_error_type_eq_should_distinguish_variants() {
            for (i, (left, _)) in TYPES.iter().enumerate() {
                for (j, (right, _)) in TYPES.iter().enumerate() {
                    assert_eq!(left == right, i == j);
                }
            }
        }

        #[test]
        fn db_error_type_copy_should_equal_original() {
            for (ty, _) in TYPES {
                let copy = ty;

                assert_eq!(copy, ty);
            }
        }

        mod display {
            use super::*;

            mod fmt {
                use super::*;

                #[test]
                fn fmt_should_print_variant_name() {
                    for (ty, name) in TYPES {
                        assert_eq!(ty.to_string(), name);
                    }
                }
            }
        }
    }

    mod db_error_category {
        use super::*;

        #[test]
        fn db_error_category_debug_should_print_variant_name() {
            for (category, name) in CATEGORIES {
                assert_eq!(format!("{category:?}"), name);
            }
        }

        #[test]
        fn db_error_category_eq_should_distinguish_variants() {
            for (i, (left, _)) in CATEGORIES.iter().enumerate() {
                for (j, (right, _)) in CATEGORIES.iter().enumerate() {
                    assert_eq!(left == right, i == j);
                }
            }
        }

        mod display {
            use super::*;

            mod fmt {
                use super::*;

                #[test]
                fn fmt_should_print_variant_name() {
                    for (category, name) in CATEGORIES {
                        assert_eq!(category.to_string(), name);
                    }
                }
            }
        }
    }

    mod db_error {
        use super::*;

        #[test]
        fn db_error_should_be_send_and_sync() {
            assert_send_sync::<DbError>();
        }

        #[test]
        fn db_error_should_be_pointer_sized() {
            assert_eq!(size_of::<DbError>(), size_of::<usize>());
            assert_eq!(size_of::<Result<(), DbError>>(), size_of::<usize>());
            assert_eq!(size_of::<Option<DbError>>(), size_of::<usize>());
        }

        #[test]
        fn db_error_debug_should_show_fields() {
            let error = DbError::db(DbErrorType::NotEnoughData, "error");

            let text = format!("{error:?}");

            assert!(text.starts_with("DbError { description: \"error\", category: Db, ty: NotEnoughData, cause: None, source_location: "));
        }

        #[test]
        fn db_error_clone_should_copy_cause_chain() {
            let error = DbError::db(DbErrorType::NotFound, "outer")
                .caused_by(DbError::graph(DbErrorType::OutOfBounds, "inner"));

            let clone = error.clone();

            assert_eq!(clone, error);
            assert_eq!(clone.to_string(), error.to_string());
            assert_eq!(clone.source_location, error.source_location);
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_set_all_fields_and_caller_location() {
                let line = line!() + 1;
                let error = DbError::new(DbErrorCategory::Graph, DbErrorType::InvalidIndex, "text");

                assert_eq!(error.category, DbErrorCategory::Graph);
                assert_eq!(error.ty, DbErrorType::InvalidIndex);
                assert_eq!(error.description, "text");
                assert!(error.cause.is_none());
                assert_eq!(error.source_location.file(), file!());
                assert_eq!(error.source_location.line(), line);
            }

            #[test]
            fn new_should_accept_owned_and_borrowed_descriptions() {
                let borrowed = DbError::new(DbErrorCategory::Db, DbErrorType::NotFound, "text");
                let owned = DbError::new(
                    DbErrorCategory::Db,
                    DbErrorType::NotFound,
                    "text".to_string(),
                );
                let empty = DbError::new(DbErrorCategory::Db, DbErrorType::NotFound, "");

                assert_eq!(borrowed, owned);
                assert_eq!(empty.description, "");
            }
        }

        mod collections {
            use super::*;

            #[test]
            fn collections_should_set_category_type_description_and_location() {
                let line = line!() + 1;
                let error = DbError::collections(DbErrorType::NotFound, "d");

                assert_eq!(error.category, DbErrorCategory::Collections);
                assert_eq!(error.ty, DbErrorType::NotFound);
                assert_eq!(error.description, "d");
                assert!(error.cause.is_none());
                assert_eq!(error.source_location.file(), file!());
                assert_eq!(error.source_location.line(), line);
            }
        }

        mod db {
            use super::*;

            #[test]
            fn db_should_set_category_type_description_and_location() {
                let line = line!() + 1;
                let error = DbError::db(DbErrorType::TypeError, "d");

                assert_eq!(error.category, DbErrorCategory::Db);
                assert_eq!(error.ty, DbErrorType::TypeError);
                assert_eq!(error.description, "d");
                assert!(error.cause.is_none());
                assert_eq!(error.source_location.file(), file!());
                assert_eq!(error.source_location.line(), line);
            }
        }

        mod graph {
            use super::*;

            #[test]
            fn graph_should_set_category_type_description_and_location() {
                let line = line!() + 1;
                let error = DbError::graph(DbErrorType::InvalidIndex, "d");

                assert_eq!(error.category, DbErrorCategory::Graph);
                assert_eq!(error.ty, DbErrorType::InvalidIndex);
                assert_eq!(error.description, "d");
                assert!(error.cause.is_none());
                assert_eq!(error.source_location.file(), file!());
                assert_eq!(error.source_location.line(), line);
            }
        }

        mod query {
            use super::*;

            #[test]
            fn query_should_set_category_type_description_and_location() {
                let line = line!() + 1;
                let error = DbError::query(DbErrorType::NotAllowed, "d");

                assert_eq!(error.category, DbErrorCategory::Query);
                assert_eq!(error.ty, DbErrorType::NotAllowed);
                assert_eq!(error.description, "d");
                assert!(error.cause.is_none());
                assert_eq!(error.source_location.file(), file!());
                assert_eq!(error.source_location.line(), line);
            }
        }

        mod serialization {
            use super::*;

            #[test]
            fn serialization_should_set_category_type_description_and_location() {
                let line = line!() + 1;
                let error = DbError::serialization(DbErrorType::NotEnoughData, "d");

                assert_eq!(error.category, DbErrorCategory::Serialization);
                assert_eq!(error.ty, DbErrorType::NotEnoughData);
                assert_eq!(error.description, "d");
                assert!(error.cause.is_none());
                assert_eq!(error.source_location.file(), file!());
                assert_eq!(error.source_location.line(), line);
            }
        }

        mod storage {
            use super::*;

            #[test]
            fn storage_should_set_category_type_description_and_location() {
                let line = line!() + 1;
                let error = DbError::storage(DbErrorType::DbCreate, "d");

                assert_eq!(error.category, DbErrorCategory::Storage);
                assert_eq!(error.ty, DbErrorType::DbCreate);
                assert_eq!(error.description, "d");
                assert!(error.cause.is_none());
                assert_eq!(error.source_location.file(), file!());
                assert_eq!(error.source_location.line(), line);
            }
        }

        mod caused_by {
            use super::*;

            #[test]
            fn caused_by_should_set_cause() {
                let error = DbError::db(DbErrorType::NotEnoughData, "file not found");
                let new_error =
                    DbError::db(DbErrorType::NotEnoughData, "open error").caused_by(error);

                assert_eq!(
                    new_error.cause,
                    Some(DbError::db(DbErrorType::NotEnoughData, "file not found"))
                );
            }

            #[test]
            fn caused_by_should_replace_previous_cause() {
                let error = DbError::db(DbErrorType::NotFound, "outer")
                    .caused_by(DbError::db(DbErrorType::NotFound, "first"))
                    .caused_by(DbError::db(DbErrorType::TypeError, "second"));

                assert_eq!(error.into_details().cause.unwrap().description, "second");
            }

            #[test]
            fn caused_by_should_keep_own_fields() {
                let error = DbError::graph(DbErrorType::OutOfBounds, "outer")
                    .caused_by(DbError::db(DbErrorType::NotFound, "inner"));

                assert_eq!(error.category, DbErrorCategory::Graph);
                assert_eq!(error.ty, DbErrorType::OutOfBounds);
                assert_eq!(error.description, "outer");
            }
        }

        mod display {
            use super::*;

            mod fmt {
                use super::*;

                #[test]
                fn fmt_should_print_category_type_description_and_location() {
                    let error = DbError::db(DbErrorType::NotEnoughData, "outer error");

                    assert_eq!(
                        error.to_string(),
                        format!(
                            "[Db:NotEnoughData] outer error (at {})",
                            location_text(&error)
                        )
                    );
                }

                #[test]
                fn fmt_should_print_every_category_and_type() {
                    for (category, category_name) in CATEGORIES {
                        for (ty, type_name) in TYPES {
                            let error = DbError::new(category, ty, "d");

                            assert_eq!(
                                error.to_string(),
                                format!(
                                    "[{category_name}:{type_name}] d (at {})",
                                    location_text(&error)
                                )
                            );
                        }
                    }
                }

                #[test]
                fn fmt_should_print_cause_chain() {
                    let inner = DbError::db(DbErrorType::NotEnoughData, "inner error");
                    let outer = DbError::db(DbErrorType::NotEnoughData, "outer error")
                        .caused_by(inner.clone());

                    assert_eq!(
                        outer.to_string(),
                        format!(
                            "[Db:NotEnoughData] outer error (at {})\ncaused by\n  [Db:NotEnoughData] inner error (at {})",
                            location_text(&outer),
                            location_text(&inner)
                        )
                    );
                }

                #[test]
                fn fmt_should_print_nested_causes() {
                    let error = DbError::db(DbErrorType::NotFound, "a")
                        .caused_by(DbError::graph(DbErrorType::NotFound, "b"))
                        .caused_by(DbError::query(DbErrorType::NotFound, "c"));

                    let text = error.to_string();

                    assert_eq!(text.matches("caused by").count(), 1);
                    assert!(text.contains("[Db:NotFound] a"));
                    assert!(text.contains("[Query:NotFound] c"));
                    assert!(!text.contains("] b"));
                }

                #[test]
                fn fmt_should_print_empty_description() {
                    let error = DbError::db(DbErrorType::NotFound, "");

                    assert_eq!(
                        error.to_string(),
                        format!("[Db:NotFound]  (at {})", location_text(&error))
                    );
                }

                #[test]
                fn fmt_should_use_forward_slashes_in_location() {
                    let error = DbError::db(DbErrorType::NotFound, "e");

                    assert!(!error.to_string().contains('\\'));
                }
            }
        }

        mod error {
            use super::*;

            mod source {
                use super::*;

                #[test]
                fn source_should_return_cause() {
                    let error = DbError::db(DbErrorType::NotEnoughData, "open error");
                    let new_error =
                        DbError::db(DbErrorType::NotEnoughData, "file not found").caused_by(error);

                    let source = new_error.source().unwrap();

                    assert_eq!(
                        source.to_string(),
                        format!(
                            "[Db:NotEnoughData] open error (at {})",
                            location_text(new_error.cause.as_ref().unwrap())
                        )
                    );
                }

                #[test]
                fn source_without_cause_should_be_none() {
                    let error = DbError::db(DbErrorType::NotEnoughData, "file not found");

                    assert!(error.source().is_none());
                }

                #[test]
                fn source_should_walk_whole_chain() {
                    let error = DbError::db(DbErrorType::NotFound, "a")
                        .caused_by(DbError::db(DbErrorType::NotFound, "b"));
                    let error = DbError::db(DbErrorType::NotFound, "c").caused_by(error);

                    let mut depth = 0;
                    let mut current: &dyn Error = &error;
                    while let Some(next) = current.source() {
                        depth += 1;
                        current = next;
                    }

                    assert_eq!(depth, 2);
                }

                #[test]
                fn source_should_be_usable_through_box_dyn_error() {
                    let error: Box<dyn Error + Send + Sync> =
                        Box::new(DbError::db(DbErrorType::NotFound, "a"));

                    assert!(error.to_string().starts_with("[Db:NotFound] a"));
                }
            }
        }

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_io_error_should_keep_message_as_storage_error() {
                    let error = DbError::from(IOError::new(ErrorKind::NotFound, "missing"));

                    assert_eq!(error.ty, DbErrorType::TypeError);
                    assert_eq!(error.category, DbErrorCategory::Storage);
                    assert_eq!(error.description, "missing");
                }

                #[test]
                fn from_io_error_of_a_full_storage_should_be_storage_full() {
                    let io = DbError::from(IOError::from(ErrorKind::StorageFull));
                    let platform = DbError::from(
                        agplatform::Error::fs("full")
                            .with_source(IOError::from(ErrorKind::StorageFull)),
                    );

                    assert_eq!(io.ty, DbErrorType::StorageFull);
                    assert_eq!(io.category, DbErrorCategory::Storage);
                    assert_eq!(platform.ty, DbErrorType::StorageFull);
                    assert_eq!(DbErrorType::StorageFull.to_string(), "StorageFull");
                }

                #[test]
                fn from_io_error_of_an_exceeded_quota_should_be_storage_full() {
                    let io = DbError::from(IOError::from(ErrorKind::QuotaExceeded));
                    let platform = DbError::from(
                        agplatform::Error::fs("quota")
                            .with_source(IOError::from(ErrorKind::QuotaExceeded)),
                    );

                    assert_eq!(io.ty, DbErrorType::StorageFull);
                    assert_eq!(platform.ty, DbErrorType::StorageFull);
                }

                #[test]
                fn from_io_error_without_message_should_describe_kind() {
                    let error = DbError::from(IOError::from(ErrorKind::NotFound));

                    assert_eq!(error.ty, DbErrorType::TypeError);
                    assert_eq!(
                        error.description,
                        IOError::from(ErrorKind::NotFound).to_string()
                    );
                }

                #[test]
                fn from_platform_error_should_keep_description_as_storage_error() {
                    let error = DbError::from(agplatform::Error::fs("disk gone"));

                    assert_eq!(error.ty, DbErrorType::TypeError);
                    assert_eq!(error.category, DbErrorCategory::Storage);
                    assert!(error.description.contains("disk gone"));
                }

                #[test]
                fn from_utf8_error_should_be_type_error() {
                    let error = DbError::from(String::from_utf8(vec![0xdf, 0xff]).unwrap_err());

                    assert_eq!(error.ty, DbErrorType::TypeError);
                    assert!(error.description.contains("invalid utf-8"));
                }

                #[test]
                fn from_try_from_slice_error_should_be_not_enough_data() {
                    let data = Vec::<u8>::new();
                    let bytes: &[u8] = &data;
                    let source_error = TryInto::<[u8; 8]>::try_into(bytes).unwrap_err();

                    let error = DbError::from(source_error);

                    assert_eq!(error.ty, DbErrorType::NotEnoughData);
                    assert_eq!(error.category, DbErrorCategory::Db);
                }

                #[test]
                fn from_try_int_error_should_be_type_error() {
                    let source_error = TryInto::<u32>::try_into(u64::MAX).unwrap_err();

                    let error = DbError::from(source_error);

                    assert_eq!(error.ty, DbErrorType::TypeError);
                    assert_eq!(
                        error.description,
                        TryInto::<u32>::try_into(u64::MAX).unwrap_err().to_string()
                    );
                }

                #[test]
                fn from_poison_error_should_keep_message_as_poisoned() {
                    let error = DbError::from(PoisonError::<i32>::new(0));

                    assert_eq!(error.ty, DbErrorType::Poisoned);
                    assert_eq!(
                        error.description,
                        "poisoned lock: another task failed inside"
                    );
                }

                #[test]
                fn from_error_should_record_conversion_site_location() {
                    let line = line!() + 1;
                    let error = DbError::from(IOError::from(ErrorKind::NotFound));

                    assert_eq!(error.source_location.file(), file!());
                    assert_eq!(error.source_location.line(), line);
                }

                #[test]
                fn from_error_should_work_with_question_mark() {
                    fn io_fails() -> Result<(), IOError> {
                        Err(IOError::from(ErrorKind::Other))
                    }

                    fn fails() -> Result<(), DbError> {
                        Ok(io_fails()?)
                    }

                    assert_eq!(fails().unwrap_err().ty, DbErrorType::TypeError);
                }
            }
        }
    }

    mod db_error_details {
        use super::*;

        mod partial_eq {
            use super::*;

            mod eq {
                use super::*;

                #[test]
                fn eq_should_compare_description_category_type_and_cause() {
                    let base = DbError::db(DbErrorType::NotFound, "error");

                    assert_eq!(base, DbError::db(DbErrorType::NotFound, "error"));
                    assert_ne!(base, DbError::db(DbErrorType::NotFound, "other"));
                    assert_ne!(base, DbError::db(DbErrorType::TypeError, "error"));
                    assert_ne!(base, DbError::graph(DbErrorType::NotFound, "error"));
                    assert_ne!(
                        base,
                        DbError::db(DbErrorType::NotFound, "error")
                            .caused_by(DbError::db(DbErrorType::NotFound, "cause"))
                    );
                }

                #[test]
                fn eq_should_ignore_location() {
                    let left = DbError::db(DbErrorType::NotFound, "error");
                    let right = DbError::db(DbErrorType::NotFound, "error");

                    assert_ne!(left.source_location, right.source_location);
                    assert_eq!(left, right);
                }

                #[test]
                fn eq_should_compare_causes_recursively() {
                    let left = DbError::db(DbErrorType::NotFound, "a")
                        .caused_by(DbError::db(DbErrorType::NotFound, "b"));
                    let same = DbError::db(DbErrorType::NotFound, "a")
                        .caused_by(DbError::db(DbErrorType::NotFound, "b"));
                    let other = DbError::db(DbErrorType::NotFound, "a")
                        .caused_by(DbError::db(DbErrorType::NotFound, "c"));

                    let other_category = DbError::db(DbErrorType::NotFound, "a")
                        .caused_by(DbError::graph(DbErrorType::NotFound, "b"));

                    assert_eq!(left, same);
                    assert_ne!(left, other);
                    assert_ne!(left, other_category);
                }
            }
        }
    }
}
