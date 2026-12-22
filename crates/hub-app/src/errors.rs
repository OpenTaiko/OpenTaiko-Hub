//! Error texts for toasts.

use hub_core::Error;

use crate::{components::Toast, i18n::t_args};

/// A plain explanation when the cause is known, else the raw text.
pub fn describe(error: &Error) -> String {
    match error.cause_key() {
        Some(key) => hub_i18n::t(key),
        None => error.to_string(),
    }
}

/// Error toast for `key` with `{error}` filled in, copying the raw text.
pub fn error_toast(key: &str, error: &Error) -> Toast {
    Toast::error(t_args(key, &[("error", describe(error).into())])).details(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_causes_are_explained_and_others_kept() {
        assert_eq!(describe(&Error::from("weird")), "weird");
        let offline = Error::from("error sending request for url");
        assert_eq!(describe(&offline), hub_i18n::t("errors.offline"));
    }
}
