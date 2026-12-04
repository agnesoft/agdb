use crate::cluster::LEGACY_LOG_FILE;
use crate::error_code::ErrorCode;
use crate::server_db::SERVER_DB_FILE;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::utilities::is_own_file_name;
use agdb_api::config_impl::SALT_LEN;
use axum::http::StatusCode;
use ring::digest;
use ring::pbkdf2;
use ring::rand::SecureRandom;
use ring::rand::SystemRandom;
use serde::Deserialize;
use serde::Serialize;
use std::num::NonZeroU32;
use std::sync::OnceLock;

pub(crate) const PASSWORD_LEN: usize = digest::SHA256_OUTPUT_LEN;

pub(crate) static BUILTIN_PEPPER: &[u8; SALT_LEN] = std::include_bytes!("../pepper");
pub(crate) static PEPPER: OnceLock<[u8; SALT_LEN]> = OnceLock::new();
static ALGORITHM: pbkdf2::Algorithm = pbkdf2::PBKDF2_HMAC_SHA256;
static DB_SALT: [u8; SALT_LEN] = [
    198, 78, 119, 143, 114, 32, 22, 184, 167, 93, 196, 63, 154, 18, 14, 79,
];

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Password {
    pub(crate) username: String,
    pub(crate) password: [u8; PASSWORD_LEN],
    pub(crate) user_salt: [u8; SALT_LEN],
}

impl Password {
    pub(crate) fn create(user: &str, pswd: &str) -> Self {
        let rng = SystemRandom::new();
        let mut user_salt = [0_u8; SALT_LEN];
        let _ = rng.fill(&mut user_salt);
        let password = Self::password(user, user_salt, pswd);

        Self {
            username: user.to_string(),
            user_salt,
            password,
        }
    }

    pub(crate) fn new(user: &str, pswd: &[u8], salt: &[u8]) -> ServerResult<Self> {
        Ok(Self {
            username: user.to_string(),
            password: pswd.try_into()?,
            user_salt: salt.try_into()?,
        })
    }

    pub(crate) fn verify_password(&self, attempted_password: &str) -> bool {
        let salt = Self::salt(&self.username, self.user_salt);

        pbkdf2::verify(
            ALGORITHM,
            NonZeroU32::new(123_456).unwrap(),
            &salt,
            attempted_password.as_bytes(),
            &self.password,
        )
        .is_ok()
    }

    pub(crate) async fn create_async(user: String, pswd: String) -> ServerResult<Self> {
        tokio::task::spawn_blocking(move || Self::create(&user, &pswd))
            .await
            .map_err(hash_failed)
    }

    pub(crate) async fn verify_password_async(
        self,
        attempted_password: String,
    ) -> ServerResult<bool> {
        tokio::task::spawn_blocking(move || self.verify_password(&attempted_password))
            .await
            .map_err(hash_failed)
    }

    fn password(user: &str, user_salt: [u8; SALT_LEN], pswd: &str) -> [u8; PASSWORD_LEN] {
        let salt = Self::salt(user, user_salt);
        let mut out_pswd = [0u8; PASSWORD_LEN];

        pbkdf2::derive(
            ALGORITHM,
            NonZeroU32::new(123_456).unwrap(),
            &salt,
            pswd.as_bytes(),
            &mut out_pswd,
        );

        out_pswd
    }

    fn salt(user: &str, user_salt: [u8; SALT_LEN]) -> Vec<u8> {
        let mut salt = Vec::with_capacity(user.len() + SALT_LEN * 3);

        salt.extend(DB_SALT);
        salt.extend(user.as_bytes());
        salt.extend(PEPPER.get().expect("pepper should be initialized"));
        salt.extend(user_salt);

        salt
    }
}

pub(crate) fn init(pepper: Option<[u8; SALT_LEN]>) {
    PEPPER.get_or_init(|| {
        if let Some(p) = pepper {
            p
        } else {
            *BUILTIN_PEPPER
        }
    });
}

pub(crate) fn validate_password(password: &str) -> ServerResult {
    if password.len() < 8 {
        Err(ErrorCode::PasswordTooShort.into())
    } else {
        Ok(())
    }
}

pub(crate) const RESERVED_USERNAMES: [&str; 2] = [SERVER_DB_FILE, LEGACY_LOG_FILE];

pub(crate) fn validate_username(name: &str) -> ServerResult {
    if name.len() < 3 {
        Err(ErrorCode::NameTooShort.into())
    } else if !is_own_file_name(name, &RESERVED_USERNAMES) {
        Err(ServerError::new(
            StatusCode::BAD_REQUEST,
            &format!(
                "invalid user name '{}': it must not start with '.', contain '/', '\\', ':' or NUL, or be a server file name",
                name.escape_default()
            ),
        ))
    } else {
        Ok(())
    }
}

fn hash_failed(e: tokio::task::JoinError) -> ServerError {
    ServerError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        &format!("the password hash did not complete: {e}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering;

    fn ticker() -> (Arc<AtomicU64>, tokio::task::JoinHandle<()>) {
        let ticks = Arc::new(AtomicU64::new(0));
        let counter = ticks.clone();
        let handle = tokio::spawn(async move {
            loop {
                counter.fetch_add(1, Ordering::Relaxed);
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        });
        (ticks, handle)
    }

    mod password {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_with_a_malformed_hash_or_salt_should_fail() {
                let hash = [0; PASSWORD_LEN];
                let salt = [0; SALT_LEN];

                for (hash, salt) in [
                    (&hash[..PASSWORD_LEN - 1], &salt[..]),
                    (&hash[..], &salt[..SALT_LEN - 1]),
                ] {
                    let error = Password::new("alice", hash, salt).err().unwrap();

                    assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
                    assert!(!error.is_deterministic());
                }
            }
        }

        mod create {
            use super::*;

            #[test]
            fn create_should_hash_with_a_random_salt() {
                init(None);

                let password = Password::create("alice", "MyPassword123");

                assert_ne!(password.password, [0_u8; PASSWORD_LEN]);
                assert_ne!(password.user_salt, [0_u8; SALT_LEN]);
            }
        }

        mod create_async {
            use super::*;

            #[tokio::test(flavor = "current_thread")]
            async fn create_async_should_let_other_tasks_run_while_hashing() -> ServerResult {
                // GIVEN a task ticking on the same runtime
                init(None);
                let (ticks, ticker) = ticker();
                tokio::task::yield_now().await;
                let before = ticks.load(Ordering::Relaxed);

                // WHEN a password is created
                let password =
                    Password::create_async("alice".to_string(), "MyPassword123".to_string())
                        .await?;

                // THEN the other task ran during the hash
                ticker.abort();
                assert!(ticks.load(Ordering::Relaxed) > before);
                // AND the password is hashed
                assert!(password.verify_password("MyPassword123"));
                Ok(())
            }
        }

        mod verify_password_async {
            use super::*;

            #[tokio::test(flavor = "current_thread")]
            async fn verify_password_async_should_let_other_tasks_run_while_hashing() -> ServerResult
            {
                // GIVEN a stored password and a task ticking on the same runtime
                init(None);
                let password = Password::create("alice", "MyPassword123");
                let (ticks, ticker) = ticker();
                tokio::task::yield_now().await;
                let before = ticks.load(Ordering::Relaxed);

                // WHEN the password is verified
                let verified = password
                    .clone()
                    .verify_password_async("MyPassword123".to_string())
                    .await?;

                // THEN the other task ran during the hash
                ticker.abort();
                assert!(ticks.load(Ordering::Relaxed) > before);
                // AND only the matching password is accepted
                assert!(verified);
                assert!(
                    !password
                        .verify_password_async("MyPassword".to_string())
                        .await?
                );
                Ok(())
            }
        }

        mod verify_password {
            use super::*;

            #[test]
            fn verify_password_should_accept_only_the_matching_password() {
                init(None);
                let password = Password::create("alice", "MyPassword123");

                assert!(password.verify_password("MyPassword123"));
                assert!(!password.verify_password("MyPassword"));
            }

            #[test]
            fn verify_password_rebuilt_from_stored_parts_should_match() -> ServerResult {
                init(None);
                let password = Password::create("alice", "MyPassword123");

                let other =
                    Password::new(&password.username, &password.password, &password.user_salt)?;

                assert!(other.verify_password("MyPassword123"));
                assert!(!other.verify_password("MyPassword"));
                Ok(())
            }
        }
    }

    mod hash_failed {
        use super::*;

        #[tokio::test]
        async fn hash_failed_after_task_cancellation_should_return_service_unavailable() {
            let task = tokio::spawn(std::future::pending::<()>());
            task.abort();

            let error = hash_failed(task.await.unwrap_err());

            assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
            assert!(
                error
                    .description
                    .starts_with("the password hash did not complete: ")
            );
        }
    }

    mod validate_username {
        use super::*;

        #[test]
        fn validate_username_plain_names_should_be_accepted() {
            for name in ["alice", "john.doe", "a-b_c", "user@example.com"] {
                assert!(validate_username(name).is_ok(), "{name}");
            }
        }

        #[test]
        fn validate_username_short_name_should_be_too_short() {
            let error = validate_username("ab").unwrap_err();

            assert_eq!(error.status, StatusCode::from(ErrorCode::NameTooShort));
        }

        #[test]
        fn validate_username_name_outside_its_own_dir_should_be_rejected() {
            let names = [
                "...",
                "../x",
                "/tmp/x",
                "a/b",
                "a\\b",
                "C:x",
                "a\0b",
                ".agcluster",
                "agdb_server.agdb",
                "Agdb_Server.Log",
            ];

            for name in names {
                let error = validate_username(name).unwrap_err();

                assert_eq!(error.status, StatusCode::BAD_REQUEST, "{name}");
            }
        }
    }
}
