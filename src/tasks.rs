//! Tasks extension (SEP-2663, `io.modelcontextprotocol/tasks`).
//!
//! The `task_*` tools are ordinary tools for a client that did not declare
//! the tasks extension: the call blocks until the work is done. For a client
//! that did declare it, the same call returns a task handle straight away and
//! the work continues in the background, where the client polls it with
//! `tasks/get`, answers its questions with `tasks/update` and stops it with
//! `tasks/cancel`.
//!
//! [`TaskTool`] is the background form of each of those tools.

use std::time::Duration;

use rmcp::{
    ErrorData as McpError,
    handler::server::tool::parse_json_object,
    model::{CallToolResult, ContentBlock, InputRequest, JsonObject, Task},
    task_manager::{TaskContext, TaskExit, TaskManager, TaskOptions},
};

use crate::{
    mrtr,
    tools::testing::{
        TaskCancellableParams, TaskFailParams, TaskInputParams, TaskSlowComputeParams,
    },
};

/// How often a client is asked to poll a task, in milliseconds.
pub const POLL_INTERVAL_MS: u64 = 250;

/// Key of the one input request `task_input` raises.
pub const TASK_INPUT_KEY: &str = "name";

/// A tool call that can run as a background task.
#[derive(Debug)]
pub enum TaskTool {
    /// `task_slow_compute`: finish after a number of seconds.
    SlowCompute(TaskSlowComputeParams),
    /// `task_cancellable`: the same work, meant to be cancelled.
    Cancellable(TaskCancellableParams),
    /// `task_fail`: fail after a delay.
    Fail(TaskFailParams),
    /// `task_input`: ask the client a question mid-task.
    Input(TaskInputParams),
}

impl TaskTool {
    /// Recognise a task-capable tool call.
    ///
    /// Returns `Ok(None)` when `name` is not one of the task tools.
    ///
    /// # Errors
    ///
    /// Returns `-32602` when the arguments do not match the tool's parameters.
    pub fn parse(name: &str, arguments: Option<JsonObject>) -> Result<Option<Self>, McpError> {
        let arguments = arguments.unwrap_or_default();
        let tool = match name {
            "task_slow_compute" => Self::SlowCompute(parse_json_object(arguments)?),
            "task_cancellable" => Self::Cancellable(parse_json_object(arguments)?),
            "task_fail" => Self::Fail(parse_json_object(arguments)?),
            "task_input" => Self::Input(parse_json_object(arguments)?),
            _ => return Ok(None),
        };
        Ok(Some(tool))
    }

    /// Start the work in the background and return its task handle.
    #[must_use]
    pub fn spawn(self, manager: &TaskManager) -> Task {
        let options = TaskOptions::new()
            .with_poll_interval_ms(POLL_INTERVAL_MS)
            .with_status_message("Task accepted");
        manager.spawn(options, move |context| Box::pin(self.run(context)))
    }

    async fn run(self, context: TaskContext) -> Result<CallToolResult, TaskExit> {
        match self {
            Self::SlowCompute(params) => {
                work_for(&context, params.duration_secs).await?;
                Ok(text_result(format!(
                    "Computation complete after {} seconds",
                    params.duration_secs
                )))
            }
            Self::Cancellable(params) => {
                work_for(&context, params.duration_secs).await?;
                Ok(text_result(format!(
                    "Operation complete after {} seconds",
                    params.duration_secs
                )))
            }
            Self::Fail(params) => {
                work_for(&context, params.duration_secs).await?;
                Err(TaskExit::Error(McpError::internal_error(
                    params.message,
                    None,
                )))
            }
            Self::Input(params) => {
                context.set_status_message("Waiting for the client to answer");
                let request = InputRequest::Elicitation(mrtr::name_form_request(&params.message));
                let response = context.request_input(TASK_INPUT_KEY, request).await?;
                context.set_status_message("Answer received");
                Ok(text_result(mrtr::greeting_from_response(&response)))
            }
        }
    }
}

/// Work for `seconds`, one second at a time, stopping as soon as the client
/// cancels the task.
async fn work_for(context: &TaskContext, seconds: u64) -> Result<(), TaskExit> {
    for second in 0..seconds {
        context.set_status_message(format!("Working: {second}/{seconds} seconds"));
        tokio::select! {
            () = context.cancelled() => return Err(TaskExit::Cancelled),
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
    Ok(())
}

fn text_result(text: String) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text)])
}

#[cfg(test)]
mod tests {
    use rmcp::model::{TaskPayload, TaskStatus};
    use serde_json::json;

    use super::*;

    fn arguments(value: serde_json::Value) -> Option<JsonObject> {
        match value {
            serde_json::Value::Object(object) => Some(object),
            _ => None,
        }
    }

    /// Poll until the task leaves `working`/`input_required`.
    async fn settle(manager: &TaskManager, task_id: &str) -> TaskPayload {
        for _ in 0..400 {
            let task = manager.get_task(task_id).expect("task exists");
            if task.status().is_terminal() {
                return task.payload;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("task {task_id} did not settle");
    }

    fn completed_text(payload: TaskPayload) -> String {
        let TaskPayload::Completed { result } = payload else {
            panic!("expected a completed task, got {payload:?}");
        };
        let result: CallToolResult =
            serde_json::from_value(serde_json::Value::Object(result)).unwrap();
        result.content[0].as_text().unwrap().text.clone()
    }

    #[test]
    fn parse_ignores_ordinary_tools() {
        assert!(TaskTool::parse("add", None).unwrap().is_none());
    }

    #[test]
    fn parse_applies_parameter_defaults() {
        let Some(TaskTool::SlowCompute(params)) =
            TaskTool::parse("task_slow_compute", None).unwrap()
        else {
            panic!("expected task_slow_compute");
        };
        assert_eq!(params.duration_secs, 5);
    }

    #[test]
    fn parse_rejects_malformed_arguments() {
        let error = TaskTool::parse("task_fail", arguments(json!({"duration_secs": "soon"})))
            .expect_err("a string is not a duration");
        assert_eq!(error.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    }

    #[tokio::test]
    async fn slow_compute_completes() {
        let manager = TaskManager::new();
        let task = TaskTool::parse("task_slow_compute", arguments(json!({"duration_secs": 0})))
            .unwrap()
            .unwrap()
            .spawn(&manager);
        assert_eq!(task.status, TaskStatus::Working);
        assert_eq!(task.poll_interval_ms, Some(POLL_INTERVAL_MS));

        let text = completed_text(settle(&manager, &task.task_id).await);
        assert_eq!(text, "Computation complete after 0 seconds");
    }

    #[tokio::test]
    async fn cancellable_completes_when_left_alone() {
        let manager = TaskManager::new();
        let task = TaskTool::parse("task_cancellable", arguments(json!({"duration_secs": 0})))
            .unwrap()
            .unwrap()
            .spawn(&manager);
        let text = completed_text(settle(&manager, &task.task_id).await);
        assert_eq!(text, "Operation complete after 0 seconds");
    }

    #[tokio::test]
    async fn cancel_settles_as_cancelled() {
        let manager = TaskManager::new();
        let task = TaskTool::parse("task_cancellable", arguments(json!({"duration_secs": 60})))
            .unwrap()
            .unwrap()
            .spawn(&manager);
        manager.cancel_task(&task.task_id).unwrap();
        let payload = settle(&manager, &task.task_id).await;
        assert_eq!(payload.status(), TaskStatus::Cancelled);
    }

    #[tokio::test]
    async fn fail_settles_as_failed_with_the_message() {
        let manager = TaskManager::new();
        let task = TaskTool::parse(
            "task_fail",
            arguments(json!({"duration_secs": 0, "message": "boom"})),
        )
        .unwrap()
        .unwrap()
        .spawn(&manager);
        let payload = settle(&manager, &task.task_id).await;
        assert_eq!(payload.status(), TaskStatus::Failed);
        assert!(format!("{payload:?}").contains("boom"));
    }

    #[tokio::test]
    async fn input_waits_for_the_client_then_completes() {
        let manager = TaskManager::new();
        let task = TaskTool::parse("task_input", None)
            .unwrap()
            .unwrap()
            .spawn(&manager);

        // The task parks in `input_required` with one outstanding request.
        let mut waiting = None;
        for _ in 0..400 {
            let detailed = manager.get_task(&task.task_id).unwrap();
            if detailed.status() == TaskStatus::InputRequired {
                waiting = Some(detailed);
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let waiting = waiting.expect("task should ask for input");
        let TaskPayload::InputRequired { input_requests } = waiting.payload else {
            panic!("expected outstanding input requests");
        };
        assert!(input_requests.contains_key(TASK_INPUT_KEY));

        let mut responses = rmcp::model::InputResponses::new();
        responses.insert(
            TASK_INPUT_KEY.to_string(),
            json!({"action": "accept", "content": {"name": "Ferris"}}),
        );
        manager.update_task(&task.task_id, responses).unwrap();

        let text = completed_text(settle(&manager, &task.task_id).await);
        assert_eq!(text, "Hello, Ferris!");
    }
}
