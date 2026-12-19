use crate::chat::{ChatOptionsSet, ChatResponseFormat, JsonSchemaDialect, sanitize_json_schema};
use serde_json::Value;

pub(crate) enum OpenAiResponseFormatPlan {
    None,
    JsonMode,
    JsonSchema { name: String, schema: Value },
}

pub(crate) fn response_format_plan(options: &ChatOptionsSet<'_, '_>) -> OpenAiResponseFormatPlan {
    match options.response_format() {
        None => OpenAiResponseFormatPlan::None,
        Some(ChatResponseFormat::JsonMode) => OpenAiResponseFormatPlan::JsonMode,
        Some(ChatResponseFormat::JsonSpec(spec)) => OpenAiResponseFormatPlan::JsonSchema {
            name: spec.name.clone(),
            schema: sanitize_json_schema(&spec.schema, JsonSchemaDialect::OpenAiStrict),
        },
    }
}

pub(crate) fn tool_parameters_schema(schema: Option<Value>, strict: bool) -> Option<Value> {
    if strict {
        schema.map(|schema| sanitize_json_schema(&schema, JsonSchemaDialect::OpenAiStrictTool))
    } else {
        schema
    }
}
