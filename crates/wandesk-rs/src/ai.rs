//! Pure-Rust AI Driver (`responses` + `chat` completions) and Agent Tool Loop (`bash`, `read`, `write`, `edit`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct ModelConfig {
    pub driver: String,
    pub url: String,
    pub api_key: String,
    pub model: String,
    pub system: String,
}

impl ModelConfig {
    pub fn is_complete(&self) -> bool {
        !self.url.trim().is_empty() && !self.api_key.trim().is_empty() && !self.model.trim().is_empty()
    }
}

pub fn tools_schema(chat_format: bool) -> Value {
    let raw = vec![
        json!({
            "type": "function",
            "name": "bash",
            "description": "Run a bash command in the working directory.",
            "parameters": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "A one-sentence explanation of why this tool is being called" },
                    "command": { "type": "string", "description": "The command to run" },
                    "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds" }
                },
                "required": ["summary", "command"],
                "additionalProperties": false
            }
        }),
        json!({
            "type": "function",
            "name": "read",
            "description": "Read a text file, with the path relative to the working directory.",
            "parameters": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "A one-sentence explanation of why this tool is being called" },
                    "path": { "type": "string", "description": "File path" },
                    "offset": { "type": "integer", "description": "Starting line, 1-indexed" },
                    "limit": { "type": "integer", "description": "Maximum number of lines to read" }
                },
                "required": ["summary", "path"],
                "additionalProperties": false
            }
        }),
        json!({
            "type": "function",
            "name": "write",
            "description": "Write a file, overwriting it if it already exists, with the path relative to the working directory.",
            "parameters": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "A one-sentence explanation of why this tool is being called" },
                    "path": { "type": "string", "description": "File path" },
                    "content": { "type": "string", "description": "File content" }
                },
                "required": ["summary", "path", "content"],
                "additionalProperties": false
            }
        }),
        json!({
            "type": "function",
            "name": "edit",
            "description": "Modify a text file via an exact string replacement.",
            "parameters": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "A one-sentence explanation of why this tool is being called" },
                    "path": { "type": "string", "description": "File path" },
                    "old_text": { "type": "string", "description": "The original text to replace" },
                    "new_text": { "type": "string", "description": "The text to replace it with" },
                    "replace_all": { "type": "boolean", "description": "Whether to replace every match" }
                },
                "required": ["summary", "path", "old_text", "new_text"],
                "additionalProperties": false
            }
        }),
    ];
    if !chat_format {
        return Value::Array(raw);
    }
    let nested: Vec<Value> = raw
        .into_iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t["name"],
                    "description": t["description"],
                    "parameters": t["parameters"],
                }
            })
        })
        .collect();
    Value::Array(nested)
}

fn extract_text_from_item(item: &Value) -> String {
    if let Some(s) = item.get("content").and_then(Value::as_str) {
        return s.to_string();
    }
    if let Some(arr) = item.get("content").and_then(Value::as_array) {
        let mut out = String::new();
        for part in arr {
            if let Some(t) = part.get("text").and_then(Value::as_str) {
                out.push_str(t);
            }
        }
        return out;
    }
    String::new()
}

pub fn to_chat_messages(input: &[Value], instructions: &str) -> Vec<Value> {
    let mut messages = Vec::new();
    if !instructions.trim().is_empty() {
        messages.push(json!({ "role": "system", "content": instructions }));
    }
    for item in input {
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
        if item_type == "function_call" {
            let call_id = item
                .get("call_id")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("call_1");
            let name = item.get("name").and_then(Value::as_str).unwrap_or("");
            let arguments = item.get("arguments").and_then(Value::as_str).unwrap_or("{}");
            messages.push(json!({
                "role": "assistant",
                "content": Value::Null,
                "tool_calls": [{
                    "id": call_id,
                    "type": "function",
                    "function": { "name": name, "arguments": arguments }
                }]
            }));
        } else if item_type == "function_call_output" {
            let call_id = item.get("call_id").and_then(Value::as_str).unwrap_or("call_1");
            let output = item.get("output").and_then(Value::as_str).unwrap_or("");
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": output
            }));
        } else if item_type == "reasoning" {
            continue;
        } else {
            let role = item
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or(if item_type == "message" { "assistant" } else { "user" });
            let text = extract_text_from_item(item);
            if !text.is_empty() {
                messages.push(json!({ "role": role, "content": text }));
            }
        }
    }
    messages
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct AiTurnResult {
    pub text: String,
    pub items: Vec<Value>,
    pub usage: Value,
    pub status: String,
}

pub fn complete_once(
    cfg: &ModelConfig,
    instructions: &str,
    input: &[Value],
    with_tools: bool,
) -> Result<AiTurnResult, String> {
    if !cfg.is_complete() {
        return Err("Missing endpoint URL, API key, or model name".to_string());
    }

    let is_chat = cfg.driver == "chat" || cfg.url.ends_with("/chat/completions");
    let payload = if is_chat {
        let mut p = json!({
            "model": cfg.model,
            "messages": to_chat_messages(input, instructions),
            "stream": false,
        });
        if with_tools {
            p["tools"] = tools_schema(true);
            p["tool_choice"] = json!("auto");
        }
        p
    } else {
        let mut p = json!({
            "model": cfg.model,
            "input": input,
            "instructions": instructions,
            "stream": false,
        });
        if with_tools {
            p["tools"] = tools_schema(false);
        }
        p
    };

    let req = ureq::post(&cfg.url)
        .timeout(Duration::from_secs(120))
        .set("Content-Type", "application/json")
        .set("Authorization", &format!("Bearer {}", cfg.api_key));

    let resp = match req.send_json(payload) {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            return Err(format!("HTTP {code}: {}", body.chars().take(400).collect::<String>()));
        }
        Err(e) => return Err(format!("Transport error: {e}")),
    };

    let raw_body = resp.into_string().map_err(|e| e.to_string())?;
    // Support both non-streaming JSON responses and SSE streams if the gateway forces SSE
    if raw_body.trim_start().starts_with("data:") || raw_body.contains("\ndata:") {
        parse_sse_response(&raw_body, is_chat)
    } else {
        let data: Value = serde_json::from_str(&raw_body)
            .map_err(|e| format!("Invalid JSON response: {e}"))?;
        parse_json_response(&data, is_chat)
    }
}

fn parse_json_response(data: &Value, is_chat: bool) -> Result<AiTurnResult, String> {
    if is_chat {
        let choice = data
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .ok_or_else(|| "No choices in chat completion".to_string())?;
        let msg = choice.get("message").cloned().unwrap_or_else(|| json!({}));
        let mut items = Vec::new();
        let text = msg
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !text.is_empty() {
            items.push(json!({
                "type": "message",
                "id": format!("msg_{}", Uuid::new_v4().simple()),
                "role": "assistant",
                "status": "completed",
                "content": [{ "type": "output_text", "text": text, "annotations": [] }]
            }));
        }
        if let Some(calls) = msg.get("tool_calls").and_then(Value::as_array) {
            for c in calls {
                let call_id = c.get("id").and_then(Value::as_str).unwrap_or("call_1");
                let name = c
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let args = c
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(Value::as_str)
                    .unwrap_or("{}");
                items.push(json!({
                    "type": "function_call",
                    "id": format!("fc_{}", Uuid::new_v4().simple()),
                    "call_id": call_id,
                    "name": name,
                    "arguments": args,
                    "status": "completed"
                }));
            }
        }
        let u = data.get("usage").cloned().unwrap_or_else(|| json!({}));
        let in_tok = u.get("prompt_tokens").or_else(|| u.get("input_tokens")).and_then(Value::as_i64).unwrap_or(0);
        let out_tok = u.get("completion_tokens").or_else(|| u.get("output_tokens")).and_then(Value::as_i64).unwrap_or(0);
        Ok(AiTurnResult {
            text,
            items,
            usage: json!({
                "input_tokens": in_tok,
                "output_tokens": out_tok,
                "total_tokens": in_tok + out_tok
            }),
            status: "completed".to_string(),
        })
    } else {
        let mut items = Vec::new();
        let mut text = String::new();
        if let Some(out_arr) = data.get("output").and_then(Value::as_array) {
            for item in out_arr {
                items.push(item.clone());
                if item.get("type").and_then(Value::as_str) == Some("message") {
                    text.push_str(&extract_text_from_item(item));
                }
            }
        } else if let Some(s) = data.get("output_text").and_then(Value::as_str) {
            text = s.to_string();
            items.push(json!({
                "type": "message",
                "id": format!("msg_{}", Uuid::new_v4().simple()),
                "role": "assistant",
                "status": "completed",
                "content": [{ "type": "output_text", "text": text, "annotations": [] }]
            }));
        }
        let usage = data.get("usage").cloned().unwrap_or_else(|| json!({ "input_tokens": 0, "output_tokens": 0 }));
        Ok(AiTurnResult {
            text,
            items,
            usage,
            status: "completed".to_string(),
        })
    }
}

fn parse_sse_response(raw: &str, is_chat: bool) -> Result<AiTurnResult, String> {
    let mut text = String::new();
    let mut items = Vec::new();
    let mut usage = json!({ "input_tokens": 0, "output_tokens": 0 });
    for line in raw.lines() {
        let line = line.trim();
        if !line.starts_with("data:") {
            continue;
        }
        let payload = line[5..].trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<Value>(payload) else {
            continue;
        };
        if is_chat {
            if let Some(delta) = ev
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|c| c.get("delta"))
            {
                if let Some(c) = delta.get("content").and_then(Value::as_str) {
                    text.push_str(c);
                }
            }
            if let Some(u) = ev.get("usage") {
                usage = u.clone();
            }
        } else {
            let ev_type = ev.get("type").and_then(Value::as_str).unwrap_or("");
            if ev_type == "response.output_text.delta" {
                if let Some(d) = ev.get("delta").and_then(Value::as_str) {
                    text.push_str(d);
                }
            } else if ev_type == "response.output_item.done" {
                if let Some(item) = ev.get("item") {
                    items.push(item.clone());
                }
            } else if ev_type == "response.completed" {
                if let Some(u) = ev.get("response").and_then(|r| r.get("usage")) {
                    usage = u.clone();
                }
            }
        }
    }
    if items.is_empty() && !text.is_empty() {
        items.push(json!({
            "type": "message",
            "id": format!("msg_{}", Uuid::new_v4().simple()),
            "role": "assistant",
            "status": "completed",
            "content": [{ "type": "output_text", "text": text, "annotations": [] }]
        }));
    }
    Ok(AiTurnResult {
        text,
        items,
        usage,
        status: "completed".to_string(),
    })
}

pub fn run_agent_loop<F>(
    cfg: &ModelConfig,
    instructions: &str,
    initial_input: &[Value],
    workdir: &Path,
    max_rounds: usize,
    mut on_event: F,
) -> Result<AiTurnResult, String>
where
    F: FnMut(&str, &Value),
{
    let mut generated: Vec<Value> = Vec::new();
    let mut total_in = 0i64;
    let mut total_out = 0i64;

    for _round in 0..max_rounds.max(1) {
        let mut cur_input = initial_input.to_vec();
        cur_input.extend(generated.clone());

        let turn = complete_once(cfg, instructions, &cur_input, true)?;
        total_in += turn.usage.get("input_tokens").and_then(Value::as_i64).unwrap_or(0);
        total_out += turn.usage.get("output_tokens").and_then(Value::as_i64).unwrap_or(0);

        let mut calls = Vec::new();
        for item in &turn.items {
            generated.push(item.clone());
            let t = item.get("type").and_then(Value::as_str).unwrap_or("");
            if t == "message" {
                on_event("message", &json!({ "item": item }));
            } else if t == "reasoning" {
                on_event("reasoning", &json!({ "item": item }));
            } else if t == "function_call" {
                on_event("function_call", &json!({ "phase": "completed", "item": item }));
                calls.push(item.clone());
            }
        }

        if calls.is_empty() {
            let final_text = generated
                .iter()
                .filter(|i| i.get("type").and_then(Value::as_str) == Some("message"))
                .map(extract_text_from_item)
                .collect::<Vec<_>>()
                .join("");
            let usage = json!({
                "input_tokens": total_in,
                "output_tokens": total_out,
                "total_tokens": total_in + total_out
            });
            on_event("done", &json!({ "status": "completed", "usage": usage }));
            return Ok(AiTurnResult {
                text: final_text,
                items: generated,
                usage,
                status: "completed".to_string(),
            });
        }

        for call in calls {
            let call_id = call.get("call_id").and_then(Value::as_str).unwrap_or("call_1");
            let name = call.get("name").and_then(Value::as_str).unwrap_or("");
            let args_str = call.get("arguments").and_then(Value::as_str).unwrap_or("{}");
            let args: Value = serde_json::from_str(args_str).unwrap_or_else(|_| json!({}));

            let tool_out = execute_tool(name, &args, workdir);
            let out_item = json!({
                "type": "function_call_output",
                "call_id": call_id,
                "output": serde_json::to_string(&tool_out).unwrap_or_else(|_| "{}".to_string())
            });
            generated.push(out_item.clone());
            on_event("function_call_output", &json!({ "item": out_item }));
        }
    }

    Err(format!("Reached tool loop limit ({max_rounds})"))
}

fn execute_tool(name: &str, args: &Value, workdir: &Path) -> Value {
    match name {
        "bash" => exec_bash(args, workdir),
        "read" => exec_read(args, workdir),
        "write" => exec_write(args, workdir),
        "edit" => exec_edit(args, workdir),
        other => json!({ "error": format!("Unknown tool: {other}") }),
    }
}

fn resolve_in_workdir(workdir: &Path, rel: &str) -> PathBuf {
    let p = Path::new(rel);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        workdir.join(p)
    }
}

fn exec_bash(args: &Value, workdir: &Path) -> Value {
    let command = args.get("command").and_then(Value::as_str).unwrap_or("");
    if command.is_empty() {
        return json!({ "exit_code": -1, "stdout": "", "stderr": "command must not be empty" });
    }
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(120_000)
        .clamp(1_000, 600_000);

    let mut child = match Command::new("/bin/bash")
        .arg("-lc")
        .arg(command)
        .current_dir(workdir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return json!({ "exit_code": -1, "stdout": "", "stderr": e.to_string() }),
    };

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break,
        }
    }

    let Ok(out) = child.wait_with_output() else {
        return json!({ "exit_code": -1, "stdout": "", "stderr": "failed to collect output" });
    };
    let stdout: String = String::from_utf8_lossy(&out.stdout).chars().take(40_000).collect();
    let stderr: String = String::from_utf8_lossy(&out.stderr).chars().take(40_000).collect();
    json!({
        "exit_code": out.status.code().unwrap_or(-1),
        "stdout": stdout,
        "stderr": stderr
    })
}

fn exec_read(args: &Value, workdir: &Path) -> Value {
    let Some(rel) = args.get("path").and_then(Value::as_str) else {
        return json!({ "error": "path must not be empty" });
    };
    let file = resolve_in_workdir(workdir, rel);
    let content = match fs::read_to_string(&file) {
        Ok(c) => c.replace("\r\n", "\n"),
        Err(e) => return json!({ "error": e.to_string() }),
    };
    let lines: Vec<&str> = content.lines().collect();
    let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(1).max(1) as usize;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(2000)
        .clamp(1, 2000) as usize;
    let start = (offset - 1).min(lines.len());
    let end = (start + limit).min(lines.len());
    let slice = &lines[start..end];
    let body: String = slice.join("\n").chars().take(30_000).collect();
    json!({
        "path": file.to_string_lossy(),
        "content": body,
        "offset": offset,
        "lines": slice.len(),
        "total_lines": lines.len()
    })
}

fn exec_write(args: &Value, workdir: &Path) -> Value {
    let Some(rel) = args.get("path").and_then(Value::as_str) else {
        return json!({ "error": "path must not be empty" });
    };
    let content = args.get("content").and_then(Value::as_str).unwrap_or("");
    let file = resolve_in_workdir(workdir, rel);
    if let Some(parent) = file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match fs::write(&file, content) {
        Ok(()) => json!({ "path": file.to_string_lossy(), "bytes": content.len() }),
        Err(e) => json!({ "error": e.to_string() }),
    }
}

fn exec_edit(args: &Value, workdir: &Path) -> Value {
    let Some(rel) = args.get("path").and_then(Value::as_str) else {
        return json!({ "error": "path must not be empty" });
    };
    let Some(old_text) = args.get("old_text").and_then(Value::as_str) else {
        return json!({ "error": "old_text must not be empty" });
    };
    let new_text = args.get("new_text").and_then(Value::as_str).unwrap_or("");
    let replace_all = args.get("replace_all").and_then(Value::as_bool).unwrap_or(false);
    let file = resolve_in_workdir(workdir, rel);
    let raw = match fs::read_to_string(&file) {
        Ok(c) => c.replace("\r\n", "\n"),
        Err(e) => return json!({ "error": e.to_string() }),
    };
    let target = old_text.replace("\r\n", "\n");
    let replacement = new_text.replace("\r\n", "\n");
    let matches = raw.matches(&target).count();
    if matches == 0 {
        return json!({ "error": "old_text not found" });
    }
    if matches > 1 && !replace_all {
        return json!({ "error": format!("old_text occurs {matches} times; provide unique text or set replace_all") });
    }
    let updated = if replace_all {
        raw.replace(&target, &replacement)
    } else {
        raw.replacen(&target, &replacement, 1)
    };
    match fs::write(&file, updated) {
        Ok(()) => json!({
            "path": file.to_string_lossy(),
            "replacements": if replace_all { matches } else { 1 }
        }),
        Err(e) => json!({ "error": e.to_string() }),
    }
}
