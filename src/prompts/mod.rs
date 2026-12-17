//! Prompt implementations for the MCP test server.

pub mod templates;

use crate::{mrtr, server::McpTestServer};
use rmcp::{
    ErrorData as McpError,
    model::{
        GetPromptRequestParams, GetPromptResponse, GetPromptResult, InputRequest, PromptMessage,
    },
};
use std::collections::HashMap;

/// Convert JSON arguments map to a `HashMap<String, String>`.
///
/// This handles converting JSON values to strings, stripping quotes if necessary.
#[must_use]
pub fn convert_json_args(
    args: Option<rmcp::serde_json::Map<String, rmcp::serde_json::Value>>,
) -> HashMap<String, String> {
    args.map_or_default(|args| {
        args.into_iter()
            .map(|(k, v)| {
                let value = v
                    .as_str()
                    .map_or_else(|| v.to_string().trim_matches('"').to_string(), String::from);
                (k, value)
            })
            .collect()
    })
}

/// Get a prompt by name with the given arguments.
///
/// # Errors
///
/// Returns an error if the prompt is not found or if required arguments are missing.
pub fn get_prompt_by_name<S: std::hash::BuildHasher>(
    name: &str,
    arguments: &HashMap<String, String, S>,
) -> Result<(Vec<PromptMessage>, Option<String>), McpError> {
    // Generate prompt messages
    let messages = templates::generate_prompt(name, arguments)?;

    // Find prompt metadata for description
    let prompt = templates::get_all_prompts()
        .into_iter()
        .find(|p| p.name == name);

    Ok((messages, prompt.and_then(|p| p.description)))
}

impl McpTestServer {
    /// Get a specific prompt with substituted arguments.
    ///
    /// The `mrtr_greeting` prompt asks for its `name` argument when it was
    /// left out: the first call returns an input request, the retry carries
    /// the answer (multi round-trip request, protocol `2026-07-28`).
    pub(crate) fn get_prompt_impl(
        &self,
        request: GetPromptRequestParams,
    ) -> Result<GetPromptResponse, McpError> {
        const SCOPE: &str = "prompts/get:mrtr_greeting";

        let mut arguments = convert_json_args(request.arguments);

        if request.name == templates::MRTR_GREETING_PROMPT && !arguments.contains_key("name") {
            let Some(sealed) = request.request_state else {
                let state = self.state_codec().seal(SCOPE, &request.name)?;
                let question =
                    InputRequest::Elicitation(mrtr::name_form_request("Who should be greeted?"));
                return Ok(mrtr::ask(question, state).into());
            };
            self.state_codec().open::<String>(SCOPE, &sealed)?;
            let name = request
                .input_responses
                .as_ref()
                .and_then(|responses| responses.get(mrtr::ANSWER_KEY))
                .and_then(|response| response["content"]["name"].as_str())
                .ok_or_else(|| {
                    McpError::invalid_params("The request for a name was not accepted", None)
                })?;
            arguments.insert("name".to_owned(), name.to_owned());
        }

        let (messages, description) = get_prompt_by_name(&request.name, &arguments)?;

        let mut result = GetPromptResult::new(messages);
        if let Some(desc) = description {
            result = result.with_description(desc);
        }
        Ok(result.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_convert_json_args_empty() {
        let result = convert_json_args(None);
        assert!(result.is_empty());
    }

    #[test]
    fn test_convert_json_args_string_value() {
        let mut map = rmcp::serde_json::Map::new();
        map.insert("name".to_string(), rmcp::serde_json::json!("Alice"));
        let result = convert_json_args(Some(map));
        assert_eq!(result.get("name"), Some(&"Alice".to_string()));
    }

    #[test]
    fn test_convert_json_args_number_value() {
        let mut map = rmcp::serde_json::Map::new();
        map.insert("count".to_string(), rmcp::serde_json::json!(42));
        let result = convert_json_args(Some(map));
        assert_eq!(result.get("count"), Some(&"42".to_string()));
    }

    #[test]
    fn test_get_prompt_by_name_greeting() {
        let mut args = HashMap::new();
        args.insert("name".to_string(), "Test".to_string());
        let (messages, description) = get_prompt_by_name("greeting", &args).unwrap();
        assert_ne!(messages.len(), 0);
        assert!(description.is_some());
    }

    #[test]
    fn test_get_prompt_by_name_code_review() {
        let mut args = HashMap::new();
        args.insert("code".to_string(), "fn main() {}".to_string());
        args.insert("language".to_string(), "rust".to_string());
        let (messages, description) = get_prompt_by_name("code_review", &args).unwrap();
        assert_ne!(messages.len(), 0);
        assert!(description.is_some());
    }

    #[test]
    fn test_get_prompt_by_name_unknown() {
        let args = HashMap::new();
        let result = get_prompt_by_name("nonexistent", &args);
        assert!(result.is_err());
    }
}
