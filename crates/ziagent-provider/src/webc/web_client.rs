use crate::Headers;
use crate::webc::Result;
use reqwest::{Method, RequestBuilder};
use serde_json::Value;

#[derive(Debug)]
pub struct WebClient {
    reqwest_client: reqwest::Client,
}

impl WebClient {
    pub fn from_reqwest_client(reqwest_client: reqwest::Client) -> Self {
        WebClient { reqwest_client }
    }

    pub fn new_req_builder(
        &self,
        url: &str,
        headers: &Headers,
        content: &Value,
    ) -> Result<RequestBuilder> {
        let mut reqwest_builder = self.reqwest_client.request(Method::POST, url);
        for (k, v) in headers.iter() {
            reqwest_builder = reqwest_builder.header(k, v);
        }
        Ok(reqwest_builder.json(content))
    }
}
