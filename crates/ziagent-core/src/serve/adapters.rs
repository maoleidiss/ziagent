use std::future::Future;
use std::pin::Pin;

use crate::{
    effect::{
        Answered, EffectFamily, EffectKind, FamilyDescriptor, HandlerDescriptor, HandlerKey, family,
    },
    error::{ErrorKind, ErrorReport},
    tool::{Tool, ToolExecutionError},
};

use super::{Dispatch, Reply, Serve};

fn wrong_family(handler: EffectFamily, kind: &EffectKind) -> ErrorReport {
    ErrorReport::new(
        ErrorKind::HandlerUnavailable,
        format!(
            "a {handler} handler cannot serve a `{}` effect",
            kind.name()
        ),
    )
}

#[cfg(any(test, feature = "test-utils"))]
pub struct ModelAdapter<Op = crate::operation::Completion> {
    label: crate::completion::ModelRef,
    model: crate::test_utils::MockCompletionModel,
    _op: std::marker::PhantomData<Op>,
}

#[cfg(any(test, feature = "test-utils"))]
impl<Op> ModelAdapter<Op> {
    pub fn new(
        label: impl Into<crate::completion::ModelRef>,
        model: crate::test_utils::MockCompletionModel,
    ) -> Self {
        Self {
            label: label.into(),
            model,
            _op: std::marker::PhantomData,
        }
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Serve for ModelAdapter<crate::operation::Completion> {
    type Family = family::Completion;

    fn descriptor(&self) -> HandlerDescriptor {
        HandlerDescriptor {
            key: crate::effect::model_key(self.label.as_str()),
            family: FamilyDescriptor::Completion {
                model: self.label.clone(),
                capabilities: Default::default(),
            },
            layers: Vec::new(),
        }
    }

    async fn serve(&self, kind: EffectKind, dispatch: Dispatch) -> Reply {
        self.model.serve_effect(kind, dispatch).await
    }
}

pub(crate) async fn call_tool<A, O>(
    kind: EffectKind,
    dispatch: Dispatch,
    bound: Option<&str>,
    call: impl AsyncFnOnce(&mut crate::tool::ToolContext, A) -> Result<O, ToolExecutionError>,
) -> Reply
where
    A: serde::de::DeserializeOwned,
    O: crate::tool::IntoToolOutput,
{
    let args = match (kind, bound) {
        (EffectKind::ToolCall { name, .. }, Some(bound)) if bound != name => {
            return Reply::Outcome(Err(ErrorReport::new(
                ErrorKind::Internal,
                format!("tool handler `{bound}` asked to run `{name}`"),
            )));
        }
        (EffectKind::ToolCall { args, .. }, _) => args,
        (other @ EffectKind::Completion { .. }, _) => {
            return Reply::Outcome(Err(wrong_family(EffectFamily::Tool, &other)));
        }
    };
    let mut context = dispatch
        .scope::<crate::tool::ToolContext>()
        .map(|inbound| inbound.for_dispatch())
        .unwrap_or_default()
        .with_scopes(dispatch.scopes());
    let result = match crate::tool::contextual::parse_tool_args::<A>(&args) {
        Ok(parsed) => crate::tool::contextual::tool_result_from(call(&mut context, parsed).await),
        Err(error) => crate::tool::ToolResult::failed(error),
    };
    if let Some(published) = dispatch.scope::<crate::tool::PublishedContext>() {
        published.publish(context);
    }
    Reply::Outcome(Ok(Answered::ToolResult { result }))
}

pub struct ToolAdapter<T> {
    tool: T,
}

impl<T: Tool> ToolAdapter<T> {
    pub fn new(tool: T) -> Self {
        Self { tool }
    }

    pub fn tool(&self) -> &T {
        &self.tool
    }

    async fn call(
        &self,
        context: &mut crate::tool::ToolContext,
        args: T::Args,
    ) -> Result<T::Output, ToolExecutionError> {
        self.tool
            .call(context, args)
            .await
            .map_err(|error| self.tool.map_error(error))
    }
}

impl<T> Serve for ToolAdapter<T>
where
    T: Tool + 'static,
{
    type Family = family::Tool;

    fn descriptor(&self) -> HandlerDescriptor {
        HandlerDescriptor {
            key: crate::effect::tool_key(T::NAME),
            family: FamilyDescriptor::Tool {
                name: T::NAME.to_owned(),
                description: self.tool.description(),
                parameters: self.tool.parameters(),
            },
            layers: Vec::new(),
        }
    }

    fn key(&self) -> HandlerKey {
        crate::effect::tool_key(T::NAME)
    }

    fn footprint(&self, kind: &EffectKind) -> Option<crate::tool::Touches> {
        match kind {
            EffectKind::ToolCall { name, args } if name == T::NAME => {
                let args = crate::tool::contextual::parse_tool_args::<T::Args>(args).ok()?;
                Some(self.tool.footprint(&args))
            }
            _ => None,
        }
    }

    async fn serve(&self, kind: EffectKind, dispatch: Dispatch) -> Reply {
        call_tool(kind, dispatch, Some(T::NAME), async |context, args| {
            self.call(context, args).await
        })
        .await
    }
}

pub type ToolFuture<'a> =
    Pin<Box<dyn Future<Output = Result<crate::tool::ToolOutput, ToolExecutionError>> + Send + 'a>>;

pub trait ToolCallback:
    for<'a> Fn(&'a mut crate::tool::ToolContext, serde_json::Value) -> ToolFuture<'a> + Send + Sync
{
}

impl<F> ToolCallback for F where
    F: for<'a> Fn(&'a mut crate::tool::ToolContext, serde_json::Value) -> ToolFuture<'a>
        + Send
        + Sync
{
}
