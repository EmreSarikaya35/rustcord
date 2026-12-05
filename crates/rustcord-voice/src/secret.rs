//! A value that must never reach a log.

use std::fmt;
use std::ops::Deref;

/// Wraps a credential or key so that `{:?}` prints a placeholder.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret<T>(pub T);

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl<T> Deref for Secret<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> From<T> for Secret<T> {
    fn from(value: T) -> Self {
        Secret(value)
    }
}

impl From<&str> for Secret<String> {
    fn from(value: &str) -> Self {
        Secret(value.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_does_not_show_in_debug_output() {
        let token: Secret<String> = "hunter2".into();
        let key = Secret(vec![7u8; 32]);
        let shown = format!("{token:?} {key:?}");
        assert!(!shown.contains("hunter2") && !shown.contains('7'));
        assert_eq!(token.as_str(), "hunter2");
    }
}
