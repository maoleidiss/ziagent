use derive_more::From;
use std::borrow::Cow;

pub type Result<T> = core::result::Result<T, Error>;

#[derive(Debug, From)]
pub enum Error {
    #[from]
    Custom(String),
}

impl core::fmt::Display for Error {
    fn fmt(&self, fmt: &mut core::fmt::Formatter) -> core::result::Result<(), core::fmt::Error> {
        write!(fmt, "{self:?}")
    }
}

impl std::error::Error for Error {}

#[derive(Clone)]
pub enum AuthData {
    Key(String),
}

impl AuthData {
    pub fn single_key_value(&self) -> Result<String> {
        let AuthData::Key(value) = self;
        Ok(value.clone())
    }
}

impl std::fmt::Debug for AuthData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AuthData::Single(REDACTED)")
    }
}

#[derive(Debug, Clone)]
pub struct Endpoint(Cow<'static, str>);

impl Endpoint {
    #[cfg(test)]
    pub fn from_static(url: &'static str) -> Self {
        Self(Cow::Borrowed(url))
    }

    pub fn from_owned(url: impl Into<String>) -> Self {
        Self(Cow::Owned(url.into()))
    }

    pub fn base_url(&self) -> &str {
        &self.0
    }
}
