use std::{future::Future, pin::Pin, sync::Arc};

use serde::Deserialize;

use crate::{
    completion::{ToolAnnotations, ToolDefinition, message::ToolName},
    serve::adapters::ToolCallback,
};

use super::{IntoToolOutput, ToolContext, ToolExecutionError, ToolOutput, ToolResult, Touches};

pub trait Tool: Sized + Send + Sync {
    const NAME: &'static str;

    type Args: for<'de> Deserialize<'de> + Send + Sync;

    type Output: IntoToolOutput;

    type Error: std::error::Error + Send + Sync + 'static;

    fn description(&self) -> String;

    fn parameters(&self) -> serde_json::Value;

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default()
    }

    fn footprint(&self, args: &Self::Args) -> Touches {
        let _ = args;
        Touches::from_annotations(&self.annotations())
    }

    fn map_error(&self, error: Self::Error) -> ToolExecutionError {
        ToolExecutionError::from_error(error)
    }

    fn call(
        &self,
        context: &mut ToolContext,
        args: Self::Args,
    ) -> impl Future<Output = Result<Self::Output, Self::Error>> + Send;
}

pub(crate) fn parse_tool_args<A>(args: &str) -> Result<A, ToolExecutionError>
where
    A: serde::de::DeserializeOwned,
{
    match crate::tool::decode::decode_text(args) {
        Ok(parsed) => Ok(parsed),
        Err(original) if args.trim() == "null" => serde_json::from_str("{}").map_err(|_| {
            ToolExecutionError::invalid_args(format!("failed to parse tool arguments: {original}"))
                .with_source(original)
        }),
        Err(error) => Err(ToolExecutionError::invalid_args(format!(
            "failed to parse tool arguments: {error}"
        ))
        .with_source(error)),
    }
}

pub(crate) fn tool_result_from<O>(outcome: Result<O, ToolExecutionError>) -> ToolResult
where
    O: IntoToolOutput,
{
    match outcome.and_then(IntoToolOutput::into_tool_output) {
        Ok(output) => ToolResult::success(output),
        Err(error) => ToolResult::failed(error),
    }
}

#[derive(Clone)]
pub struct DynamicTool {
    definition: ToolDefinition,
    callback: Arc<dyn ToolCallback>,
}

impl DynamicTool {
    pub fn new<F>(
        name: ToolName,
        description: impl Into<String>,
        parameters: serde_json::Value,
        callback: F,
    ) -> Self
    where
        F: Fn(
                serde_json::Value,
            ) -> Pin<Box<dyn Future<Output = Result<ToolOutput, ToolExecutionError>> + Send>>
            + Send
            + Sync
            + 'static,
    {
        Self::new_with_context(
            name,
            description,
            parameters,
            move |_context: &mut ToolContext, arguments| callback(arguments),
        )
    }

    pub fn new_with_context<F>(
        name: ToolName,
        description: impl Into<String>,
        parameters: serde_json::Value,
        callback: F,
    ) -> Self
    where
        F: ToolCallback + 'static,
    {
        Self {
            definition: ToolDefinition::new(name, description, parameters),
            callback: Arc::new(callback),
        }
    }

    pub fn with_annotations(mut self, annotations: ToolAnnotations) -> Self {
        self.definition.annotations = annotations;
        self
    }

    pub fn name(&self) -> &ToolName {
        &self.definition.name
    }

    pub fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }
}

impl crate::serve::Serve for DynamicTool {
    type Family = crate::effect::family::Tool;

    fn descriptor(&self) -> crate::effect::HandlerDescriptor {
        let ToolDefinition {
            name,
            description,
            parameters,
            ..
        } = &self.definition;
        crate::effect::HandlerDescriptor::tool(name, description, parameters.clone())
    }

    fn key(&self) -> crate::effect::HandlerKey {
        crate::effect::tool_key(&self.definition.name)
    }

    async fn serve(
        &self,
        kind: crate::effect::EffectKind,
        dispatch: crate::serve::Dispatch,
    ) -> crate::serve::Reply {
        crate::serve::adapters::call_tool(kind, dispatch, None, async |context, args| {
            (self.callback)(context, args).await
        })
        .await
    }
}

impl std::fmt::Debug for DynamicTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DynamicTool")
            .field("name", &self.definition.name)
            .finish_non_exhaustive()
    }
}

pub fn tool_name<T: Tool>() -> ToolName {
    const { assert!(!T::NAME.is_empty(), "Tool::NAME cannot be empty") };
    ToolName::new_unchecked(T::NAME)
}

pub fn tool_definition<T: Tool>(tool: &T) -> ToolDefinition {
    ToolDefinition::new(tool_name::<T>(), tool.description(), tool.parameters())
        .with_annotations(tool.annotations())
}
