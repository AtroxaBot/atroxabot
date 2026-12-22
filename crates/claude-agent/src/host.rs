//! Tools the caller itself answers, offered to the binary as an MCP server that runs in this process: what
//! the official SDK calls an SDK MCP server. The binary is told the server's name in `initialize` and then
//! sends it MCP's own messages, each in a control request (`mcp_message`) that is answered with MCP's reply.

use atroxabot_cli::METHOD_NOT_FOUND;
use atroxabot_cli::json::{field, opt_text, text};
use serde_json::{Value, json};

/// The caller's own tools ([`Options::host`](crate::Options::host)).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostTools {
    /// The server's name: the binary knows a tool of it as `mcp__<server>__<tool>`.
    pub server: String,
    /// The tools, in the order they are listed.
    pub tools: Vec<HostTool>,
}

/// One of the caller's tools.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostTool {
    /// Its name.
    pub name: String,
    /// What it does, for the model.
    pub description: String,
    /// The JSON Schema of its input.
    pub schema: Value,
}

/// A call of one of the caller's tools, from [`Event::HostCall`](crate::Event::HostCall).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostCall {
    /// What the answer refers to ([`Session::host_answer`](crate::Session::host_answer)).
    pub request_id: String,
    /// The tool's name, without its server's.
    pub tool: String,
    /// What it was called with.
    pub input: Value,
    /// The [`Block::ToolUse`](crate::Block::ToolUse) it is, when the binary says.
    pub tool_use_id: Option<String>,
}

/// What a message to the caller's server needs.
#[derive(Debug, PartialEq)]
pub(crate) enum Said {
    /// This answer, at once.
    Reply(Value),
    /// The caller: a tool was called. With the id MCP's answer goes under.
    Call(HostCall, Value),
}

impl HostTools {
    /// What `message`, which came in the control request `request_id`, asks for.
    pub(crate) fn hear(&self, request_id: &str, message: &Value) -> Said {
        let id = field(message, "id").clone();
        let params = field(message, "params");
        let result = match text(message, "method").as_str() {
            "initialize" => json!({
                "protocolVersion": opt_text(params, "protocolVersion").unwrap_or_else(|| "2025-06-18".to_owned()),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": self.server, "version": env!("CARGO_PKG_VERSION")},
            }),
            "tools/list" => json!({"tools": self.tools.iter().map(|tool| json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": tool.schema,
                // Without it the binary may keep the tool behind its tool search.
                "_meta": {"anthropic/alwaysLoad": true},
            })).collect::<Vec<_>>()}),
            "tools/call" => {
                let call = HostCall {
                    request_id: request_id.to_owned(),
                    tool: text(params, "name"),
                    input: field(params, "arguments").clone(),
                    tool_use_id: opt_text(field(params, "_meta"), "claudecode/toolUseId"),
                };
                return Said::Call(call, id);
            }
            // A notification, which MCP does not answer; the control request it came in wants an answer.
            _ if id.is_null() => return Said::Reply(json!({"jsonrpc": "2.0", "result": {}, "id": 0})),
            "ping" => json!({}),
            other => {
                let error = json!({"code": METHOD_NOT_FOUND, "message": format!("no method {other}")});
                return Said::Reply(json!({"jsonrpc": "2.0", "id": id, "error": error}));
            }
        };
        Said::Reply(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }
}

/// MCP's answer to the tool call `id`: what it said, or why it failed.
pub(crate) fn called(id: &Value, said: &str, failed: bool) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": said}], "isError": failed}})
}

/// The `control_response` that carries MCP's `reply` to the control request `request_id`.
pub(crate) fn response(request_id: &str, reply: &Value) -> Value {
    success(request_id, &json!({"mcp_response": reply}))
}

/// The `control_response` that answers the control request `request_id` with `response`.
pub(crate) fn success(request_id: &str, response: &Value) -> Value {
    json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": request_id, "response": response},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> HostTools {
        let tool = HostTool { name: "look".into(), description: "Looks.".into(), schema: json!({"type": "object"}) };
        HostTools { server: "app".into(), tools: vec![tool] }
    }

    /// The `result` of what is answered at once.
    fn result(message: &Value) -> Value {
        match tools().hear("r", message) {
            Said::Reply(reply) => {
                assert_eq!(reply["id"], message["id"]);
                reply["result"].clone()
            }
            Said::Call(..) => panic!("{message} is no call"),
        }
    }

    #[test]
    fn the_server_says_what_it_is_and_lists_its_tools() {
        let hello = result(&json!({"id": 0, "method": "initialize", "params": {"protocolVersion": "2025-11-25"}}));
        assert_eq!((&hello["protocolVersion"], &hello["serverInfo"]["name"]), (&json!("2025-11-25"), &json!("app")));
        let listed = result(&json!({"id": 1, "method": "tools/list"}));
        assert_eq!(listed["tools"][0]["name"], "look");
        assert_eq!(listed["tools"][0]["_meta"]["anthropic/alwaysLoad"], true);
        assert_eq!(result(&json!({"id": 2, "method": "ping"})), json!({}));
    }

    #[test]
    fn a_call_is_the_callers_and_its_answer_goes_back_under_its_id() {
        let message = json!({"id": 7, "method": "tools/call", "params": {
            "name": "look", "arguments": {"at": "x"}, "_meta": {"claudecode/toolUseId": "toolu_1"}}});
        let Said::Call(call, id) = tools().hear("r9", &message) else { panic!("a call") };
        assert_eq!((call.request_id.as_str(), call.tool.as_str()), ("r9", "look"));
        assert_eq!((call.tool_use_id.as_deref(), &call.input), (Some("toolu_1"), &json!({"at": "x"})));
        let answer = response("r9", &called(&id, "Seen.", false));
        let mcp = &answer["response"]["response"]["mcp_response"];
        assert_eq!((&mcp["id"], &mcp["result"]["content"][0]["text"]), (&json!(7), &json!("Seen.")));
        assert_eq!(called(&id, "No.", true)["result"]["isError"], true);
    }

    #[test]
    fn nothing_that_comes_is_left_without_an_answer() {
        for message in [json!(null), json!([]), json!({"method": "notifications/initialized"}), json!({"method": 3})] {
            assert!(matches!(tools().hear("r", &message), Said::Reply(reply) if reply["error"].is_null()), "{message}");
        }
        let unknown = tools().hear("r", &json!({"id": 4, "method": "resources/list"}));
        assert!(matches!(unknown, Said::Reply(reply) if reply["error"]["code"] == METHOD_NOT_FOUND));
        // A call with nothing in it is still one: the caller says what is wrong with it.
        assert!(
            matches!(tools().hear("r", &json!({"id": 5, "method": "tools/call"})), Said::Call(call, _) if call.tool.is_empty())
        );
    }
}
