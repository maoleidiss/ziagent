//! 将 `ziagent-harness-ext::web_tools` 的纯 Rust 联网工具挂载至 `Runtime` 与延迟能力目录。
use std::sync::{Arc, OnceLock};

use ziagent_core::tool::{Scope, Touches};
pub use ziagent_harness_ext::web_tools::*;
use ziagent_runtime::prelude::*;

use crate::capabilities::{Capabilities, CapabilityDescriptor};
use crate::native_tools::options;

fn shared_default_web_client() -> Option<Arc<WebClient>> {
    static SHARED: OnceLock<Option<Arc<WebClient>>> = OnceLock::new();
    SHARED
        .get_or_init(|| WebClient::new(WebToolsConfig::default()).ok().map(Arc::new))
        .clone()
}

pub(crate) fn install(rt: &mut Runtime) {
    let Some(client) = shared_default_web_client() else {
        return;
    };
    install_with_client(rt, client);
}

pub(crate) fn install_with_client(rt: &mut Runtime, client: Arc<WebClient>) {
    let entries: [(&str, &str); 3] = [
        (
            "web_search",
            "Web search: keyword search returning titles, URLs, and snippets.",
        ),
        (
            "web_fetch",
            "Web fetch: extract public URLs into paginated Markdown / text / HTML with SSRF protection.",
        ),
        (
            "arxiv_search",
            "arXiv search: query official Atom API for paper metadata, abstracts, and PDF links.",
        ),
    ];

    rt.tools.register_dynamic(
        build_web_search_tool(client.clone()),
        options("web_search", Touches::Reads(Scope::Paths(vec![]))),
    );
    rt.tools.register_dynamic(
        build_web_fetch_tool(client.clone()),
        options("web_fetch", Touches::Reads(Scope::Paths(vec![]))),
    );
    rt.tools.register_dynamic(
        build_arxiv_search_tool(client),
        options("arxiv_search", Touches::Reads(Scope::Paths(vec![]))),
    );

    let caps = rt.store.resource_mut::<Capabilities>();
    for (name, cap_desc) in entries {
        caps.register_native(
            CapabilityDescriptor {
                name: name.into(),
                kind: "native".into(),
                description: cap_desc.into(),
                source: "ziagent.builtin".into(),
            },
            name.into(),
        );
    }
}
