//! The per-app allow list. Empty by default: nothing is shown until a person
//! allows that app.

use std::collections::BTreeSet;

use thiserror::Error;

use super::notice::check_app_id;
use super::NoticeError;

/// Most apps that can be allowed at once.
pub const MAX_ALLOWED_APPS: usize = 200;

/// Why an app was not added to the allow list.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AllowError {
    #[error("the list of allowed apps is full")]
    Full,
    #[error("invalid app id: {0}")]
    Invalid(NoticeError),
}

/// Apps whose notices may be shown. Bounded by [`MAX_ALLOWED_APPS`].
#[derive(Default, Clone)]
pub struct AppAllowList {
    apps: BTreeSet<String>,
}

impl std::fmt::Debug for AppAllowList {
    /// The count only: which apps a person has is not for logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AppAllowList({} apps)", self.apps.len())
    }
}

impl AppAllowList {
    /// Nothing allowed.
    pub fn new() -> Self {
        Self::default()
    }

    /// Allow one app. Allowing one already on the list is fine.
    pub fn allow(&mut self, app_id: &str) -> Result<(), AllowError> {
        check_app_id(app_id).map_err(AllowError::Invalid)?;
        if !self.apps.contains(app_id) && self.apps.len() >= MAX_ALLOWED_APPS {
            return Err(AllowError::Full);
        }
        self.apps.insert(app_id.to_string());
        Ok(())
    }

    /// Stop allowing an app. Returns whether it was on the list.
    pub fn disallow(&mut self, app_id: &str) -> bool {
        self.apps.remove(app_id)
    }

    pub fn is_allowed(&self, app_id: &str) -> bool {
        self.apps.contains(app_id)
    }

    pub fn len(&self) -> usize {
        self.apps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.apps.is_empty()
    }

    /// The allowed app ids, for a settings page.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.apps.iter().map(String::as_str)
    }
}
