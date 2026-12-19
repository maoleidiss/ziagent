use derive_more::{Display, From};
use reqwest::{StatusCode, header::HeaderMap};
use value_ext::JsonValueExtError;

pub type Result<T> = core::result::Result<T, Error>;

#[allow(missing_docs)]
#[derive(Debug, From, Display)]
pub enum Error {
    #[display(
        "Response content type '{content_type}' is not JSON as expected. Response body:\n{body}"
    )]
    ResponseFailedNotJson { content_type: String, body: String },

    #[display("Response was invalid json. Cause:\n'{cause}'\nBody:\n{body}")]
    ResponseFailedInvalidJson { body: String, cause: String },

    #[display("Request failed with status code '{status}'. Response body:\n{body}")]
    ResponseFailedStatus {
        status: StatusCode,
        body: String,
        headers: Box<HeaderMap>,
    },

    #[display("JSON value extension error: {_0}")]
    #[from]
    JsonValueExt(JsonValueExtError),

    #[display("Reqwest error: {_0}")]
    #[from]
    Reqwest(reqwest::Error),
}

impl Error {
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            Error::ResponseFailedStatus { status, .. } => Some(*status),
            Error::Reqwest(reqwest_error) => reqwest_error.status(),
            _ => None,
        }
    }

    pub fn headers(&self) -> Option<&HeaderMap> {
        match self {
            Error::ResponseFailedStatus { headers, .. } => Some(headers),
            _ => None,
        }
    }
}

impl std::error::Error for Error {}
