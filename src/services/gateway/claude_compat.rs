use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

#[derive(Debug, Clone)]
struct ClientToolSpec {
    name: String,
    properties: HashSet<String>,
    normalized_props: HashMap<String, Option<String>>,
    required: Vec<String>,
    additional_properties_false: bool,
}

#[derive(Debug, Default, Clone)]
pub struct ClientToolCatalog {
    tools: Vec<ClientToolSpec>,
    exact: HashMap<String, usize>,
    lower: HashMap<String, usize>,
    normalized: HashMap<String, usize>,
}

const SEMANTIC_ALIASES: &[(&[&str], &[&str])] = &[
    (
        &[
            "shell",
            "sh",
            "exec",
            "execute",
            "run_command",
            "execute_command",
            "run_shell_command",
            "terminal",
            "cmd",
            "command",
            "powershell",
        ],
        &["Bash", "Shell", "Terminal", "Exec"],
    ),
    (
        &[
            "read",
            "read_file",
            "view_file",
            "cat",
            "open_file",
            "get_file",
            "read_text_file",
        ],
        &["Read", "ReadFile"],
    ),
    (
        &[
            "write",
            "write_file",
            "create_file",
            "save_file",
            "write_to_file",
            "create_text_file",
        ],
        &["Write", "WriteFile"],
    ),
    (
        &[
            "edit",
            "edit_file",
            "replace_in_file",
            "patch_file",
            "str_replace",
            "str_replace_editor",
            "apply_patch",
            "update_file",
        ],
        &["Edit", "MultiEdit", "EditFile"],
    ),
    (
        &["glob", "find_files", "list_files", "file_search", "search_files"],
        &["Glob", "LS"],
    ),
    (&["ls", "list_dir", "list_directory", "dir"], &["LS", "Glob"]),
    (
        &[
            "grep",
            "search",
            "grep_search",
            "ripgrep",
            "rg",
            "find_in_files",
            "code_search",
            "text_search",
        ],
        &["Grep"],
    ),
    (
        &["webfetch", "web_fetch", "fetch", "fetch_url", "http_get", "get_url"],
        &["WebFetch"],
    ),
    (
        &[
            "websearch",
            "web_search",
            "search_web",
            "google_search",
            "internet_search",
        ],
        &["WebSearch"],
    ),
    (
        &["subagent", "task", "spawn_agent", "delegate", "call_agent"],
        &["Agent", "Task"],
    ),
    (
        &["question", "ask_user", "ask_question", "askuserquestion", "user_input"],
        &["AskUserQuestion"],
    ),
    (
        &["todowrite", "todo_write", "update_todo", "write_todos", "todos"],
        &["TodoWrite"],
    ),
    (&["skill", "use_skill", "load_skill", "run_skill"], &["Skill"]),
    (&["notebook_edit", "notebookedit", "edit_notebook"], &["NotebookEdit"]),
];

const PARAM_SYNONYMS: &[(&[&str], &str)] = &[
    (
        &[
            "path",
            "filePath",
            "filepath",
            "file",
            "filename",
            "target_file",
            "targetFile",
            "file_name",
        ],
        "file_path",
    ),
    (
        &[
            "file_path",
            "filePath",
            "filepath",
            "dir",
            "directory",
            "folder",
            "root",
            "cwd",
            "workdir",
        ],
        "path",
    ),
    (
        &[
            "oldString",
            "old_str",
            "oldText",
            "old_text",
            "search",
            "find",
            "original",
            "target_str",
        ],
        "old_string",
    ),
    (
        &[
            "newString",
            "new_str",
            "newText",
            "new_text",
            "replace",
            "replacement",
            "replace_str",
        ],
        "new_string",
    ),
    (&["replaceAll", "all"], "replace_all"),
    (&["cmd", "script", "shell_command", "shellCommand"], "command"),
    (&["timeout_ms", "timeoutMs"], "timeout"),
    (&["background", "runInBackground", "async"], "run_in_background"),
    (
        &["include", "file_pattern", "filePattern", "file_glob", "filter"],
        "glob",
    ),
    (&["query", "regex", "search_term", "text"], "pattern"),
    (&["limit", "max_results", "maxResults", "max_count"], "head_limit"),
    (
        &["text", "body", "file_content", "fileContent", "contents", "data"],
        "content",
    ),
    (&["agent", "agent_type", "agentType", "type"], "subagent_type"),
    (&["sessionID", "sessionId", "session_id"], "resume"),
    (&["id", "name", "skill_name", "skillName"], "skill"),
    (&["start_line", "startLine", "line_start"], "offset"),
    (&["num_lines", "max_lines", "maxLines", "line_count"], "limit"),
];

const FOREIGN_LEFTOVER_KEYS: &[&str] = &[
    "workdir",
    "cwd",
    "background",
    "hidden",
    "literal",
    "caseSensitive",
    "format",
    "timeout",
];

fn normalize_key(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn posix_single_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

impl ClientToolCatalog {
    pub fn from_claude_request(body: &Value) -> Self {
        let mut catalog = Self::default();
        let Some(tools) = body.get("tools").and_then(Value::as_array) else {
            return catalog;
        };

        for tool in tools {
            let Some(name) = tool
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let schema = tool.get("input_schema");
            let properties: HashSet<String> = schema
                .and_then(|s| s.get("properties"))
                .and_then(Value::as_object)
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default();
            let mut normalized_props: HashMap<String, Option<String>> = HashMap::new();
            for prop in &properties {
                let norm = normalize_key(prop);
                normalized_props
                    .entry(norm)
                    .and_modify(|existing| *existing = None)
                    .or_insert_with(|| Some(prop.clone()));
            }
            let required = schema
                .and_then(|s| s.get("required"))
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let additional_properties_false = schema
                .and_then(|s| s.get("additionalProperties"))
                .and_then(Value::as_bool)
                == Some(false);

            let idx = catalog.tools.len();
            catalog.exact.insert(name.to_string(), idx);
            catalog.lower.entry(name.to_ascii_lowercase()).or_insert(idx);
            let norm_name = normalize_key(name);
            if !norm_name.is_empty() {
                catalog.normalized.entry(norm_name).or_insert(idx);
            }
            catalog.tools.push(ClientToolSpec {
                name: name.to_string(),
                properties,
                normalized_props,
                required,
                additional_properties_false,
            });
        }
        catalog
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    pub fn has_tool(&self, name: &str) -> bool {
        self.exact.contains_key(name.trim())
    }

    pub fn resolve_tool_name(&self, raw_name: &str) -> (String, bool) {
        let trimmed = raw_name.trim();
        if trimmed.is_empty() || self.tools.is_empty() {
            return (raw_name.to_string(), false);
        }
        if let Some(&idx) = self.exact.get(trimmed) {
            return (self.tools[idx].name.clone(), false);
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(&idx) = self.lower.get(&lower) {
            return (self.tools[idx].name.clone(), true);
        }
        let norm = normalize_key(trimmed);
        if !norm.is_empty()
            && let Some(&idx) = self.normalized.get(&norm)
        {
            return (self.tools[idx].name.clone(), true);
        }
        for (sources, candidates) in SEMANTIC_ALIASES {
            if sources.contains(&lower.as_str()) {
                for candidate in *candidates {
                    if let Some(&idx) = self.lower.get(&candidate.to_ascii_lowercase()) {
                        return (self.tools[idx].name.clone(), true);
                    }
                }
            }
        }
        (raw_name.to_string(), false)
    }

    fn spec_for(&self, resolved_name: &str) -> Option<&ClientToolSpec> {
        let trimmed = resolved_name.trim();
        self.exact
            .get(trimmed)
            .or_else(|| self.lower.get(&trimmed.to_ascii_lowercase()))
            .map(|&idx| &self.tools[idx])
    }

    pub fn normalize_tool_input(&self, resolved_name: &str, input: &mut Value) {
        if let Value::String(s) = input
            && let Ok(Value::Object(parsed)) = serde_json::from_str::<Value>(s.trim())
        {
            *input = Value::Object(parsed);
        }
        let Some(spec) = self.spec_for(resolved_name) else {
            return;
        };
        if spec.properties.is_empty() {
            return;
        }
        let Some(obj) = input.as_object_mut() else {
            return;
        };

        // a. Bash workdir/cwd folding into command
        if spec.properties.contains("command")
            && !spec.properties.contains("workdir")
            && !spec.properties.contains("cwd")
        {
            for key in ["workdir", "cwd"] {
                if let Some(dir) = obj
                    .get(key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let dir = dir.to_string();
                    if let Some(Value::String(cmd)) = obj.get_mut("command") {
                        *cmd = format!("cd {} && {cmd}", posix_single_quote(&dir));
                    }
                    obj.remove(key);
                }
            }
        }

        // b. Grep caseSensitive -> -i
        if spec.properties.contains("-i")
            && !spec.properties.contains("caseSensitive")
            && let Some(val) = obj.remove("caseSensitive").and_then(|v| v.as_bool())
            && !obj.contains_key("-i")
        {
            obj.insert("-i".into(), json!(!val));
        }

        // c. Generic case-insensitive / normalized property name match
        let unknown_keys: Vec<String> = obj.keys().filter(|k| !spec.properties.contains(*k)).cloned().collect();
        for key in unknown_keys {
            let norm = normalize_key(&key);
            if let Some(Some(target_prop)) = spec.normalized_props.get(&norm)
                && !obj.contains_key(target_prop)
                && let Some(val) = obj.remove(&key)
            {
                obj.insert(target_prop.clone(), val);
            }
        }

        // d. Explicit synonym renames
        for (from_list, to_key) in PARAM_SYNONYMS {
            if !spec.properties.contains(*to_key) || obj.contains_key(*to_key) {
                continue;
            }
            for from_key in *from_list {
                if spec.properties.contains(*from_key) {
                    continue;
                }
                if let Some(val) = obj.remove(*from_key) {
                    obj.insert((*to_key).to_string(), val);
                    break;
                }
            }
        }

        // e. Synthesize missing required fields for translated tools
        if spec.required.iter().any(|r| r == "prompt")
            && spec.properties.contains("url")
            && obj
                .get("url")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            && obj
                .get("prompt")
                .and_then(Value::as_str)
                .is_none_or(|s| s.trim().is_empty())
        {
            obj.insert(
                "prompt".into(),
                json!("Extract and summarize the relevant content from this page."),
            );
        }
        if spec.required.iter().any(|r| r == "pattern")
            && spec.properties.contains("path")
            && obj
                .get("pattern")
                .and_then(Value::as_str)
                .is_none_or(|s| s.trim().is_empty())
        {
            obj.insert("pattern".into(), json!("*"));
        }

        // f. Strip foreign leftover keys
        let to_remove: Vec<String> = obj
            .keys()
            .filter(|k| {
                !spec.properties.contains(*k)
                    && (spec.additional_properties_false || FOREIGN_LEFTOVER_KEYS.contains(&k.as_str()))
            })
            .cloned()
            .collect();
        for key in to_remove {
            obj.remove(&key);
        }
    }

    pub fn normalize_tool_args_json(&self, resolved_name: &str, raw_args: &str) -> String {
        let trimmed = raw_args.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        let Ok(mut val) = serde_json::from_str::<Value>(trimmed) else {
            return raw_args.to_string();
        };
        if let Value::String(inner) = &val
            && let Ok(parsed) = serde_json::from_str::<Value>(inner.trim())
        {
            val = parsed;
        }
        if val.is_object() {
            self.normalize_tool_input(resolved_name, &mut val);
            serde_json::to_string(&val).unwrap_or_else(|_| raw_args.to_string())
        } else {
            raw_args.to_string()
        }
    }
}

pub fn sanitize_tool_use_id(raw: &str, fallback_seed: &str, idx: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !cleaned.is_empty() {
        return cleaned;
    }
    let clean_seed: String = fallback_seed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(32)
        .collect();
    let seed = if clean_seed.is_empty() {
        "call".to_string()
    } else {
        clean_seed
    };
    format!("toolu_{seed}_{idx}")
}

pub fn reconcile_claude_response(resp: &mut Value, catalog: &ClientToolCatalog) {
    let msg_id = resp.get("id").and_then(Value::as_str).unwrap_or("msg").to_string();
    let Some(content) = resp.get_mut("content").and_then(Value::as_array_mut) else {
        return;
    };
    for (idx, block) in content.iter_mut().enumerate() {
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let Some(obj) = block.as_object_mut() else {
            continue;
        };
        let raw_id = obj.get("id").and_then(Value::as_str).unwrap_or("");
        obj.insert("id".into(), json!(sanitize_tool_use_id(raw_id, &msg_id, idx)));

        let raw_name = obj.get("name").and_then(Value::as_str).unwrap_or("");
        let (resolved_name, _) = catalog.resolve_tool_name(raw_name);
        obj.insert("name".into(), json!(resolved_name));

        let input = obj.entry("input").or_insert_with(|| Value::Object(Map::new()));
        catalog.normalize_tool_input(&resolved_name, input);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude_code_catalog() -> ClientToolCatalog {
        ClientToolCatalog::from_claude_request(&json!({
            "tools": [
                {
                    "name": "Bash",
                    "input_schema": {
                        "type": "object",
                        "properties": {
                            "command": { "type": "string" },
                            "description": { "type": "string" },
                            "timeout": { "type": "number" },
                            "run_in_background": { "type": "boolean" }
                        },
                        "required": ["command"],
                        "additionalProperties": false
                    }
                },
                {
                    "name": "Read",
                    "input_schema": {
                        "type": "object",
                        "properties": {
                            "file_path": { "type": "string" },
                            "offset": { "type": "integer" },
                            "limit": { "type": "integer" }
                        },
                        "required": ["file_path"],
                        "additionalProperties": false
                    }
                },
                {
                    "name": "Write",
                    "input_schema": {
                        "type": "object",
                        "properties": {
                            "file_path": { "type": "string" },
                            "content": { "type": "string" }
                        },
                        "required": ["file_path", "content"],
                        "additionalProperties": false
                    }
                },
                {
                    "name": "Edit",
                    "input_schema": {
                        "type": "object",
                        "properties": {
                            "file_path": { "type": "string" },
                            "old_string": { "type": "string" },
                            "new_string": { "type": "string" },
                            "replace_all": { "type": "boolean" }
                        },
                        "required": ["file_path", "old_string", "new_string"],
                        "additionalProperties": false
                    }
                },
                {
                    "name": "Glob",
                    "input_schema": {
                        "type": "object",
                        "properties": {
                            "pattern": { "type": "string" },
                            "path": { "type": "string" }
                        },
                        "required": ["pattern"],
                        "additionalProperties": false
                    }
                },
                {
                    "name": "Grep",
                    "input_schema": {
                        "type": "object",
                        "properties": {
                            "pattern": { "type": "string" },
                            "path": { "type": "string" },
                            "glob": { "type": "string" },
                            "-i": { "type": "boolean" },
                            "head_limit": { "type": "integer" }
                        },
                        "required": ["pattern"],
                        "additionalProperties": false
                    }
                },
                {
                    "name": "WebFetch",
                    "input_schema": {
                        "type": "object",
                        "properties": {
                            "url": { "type": "string" },
                            "prompt": { "type": "string" }
                        },
                        "required": ["url", "prompt"],
                        "additionalProperties": false
                    }
                },
                {
                    "name": "WebSearch",
                    "input_schema": {
                        "type": "object",
                        "properties": { "query": { "type": "string" } },
                        "required": ["query"]
                    }
                },
                {
                    "name": "Agent",
                    "input_schema": {
                        "type": "object",
                        "properties": {
                            "subagent_type": { "type": "string" },
                            "description": { "type": "string" },
                            "prompt": { "type": "string" },
                            "resume": { "type": "string" }
                        },
                        "required": ["description", "prompt"]
                    }
                },
                {
                    "name": "AskUserQuestion",
                    "input_schema": {
                        "type": "object",
                        "properties": { "questions": { "type": "array" } },
                        "required": ["questions"]
                    }
                },
                {
                    "name": "Skill",
                    "input_schema": {
                        "type": "object",
                        "properties": { "skill": { "type": "string" } },
                        "required": ["skill"]
                    }
                },
                {
                    "name": "mcp__github__list_issues",
                    "input_schema": { "type": "object", "properties": {} }
                }
            ]
        }))
    }

    #[test]
    fn resolves_case_insensitive_normalized_and_semantic_aliases() {
        let cat = claude_code_catalog();
        assert_eq!(cat.resolve_tool_name("Bash"), ("Bash".into(), false));
        assert_eq!(cat.resolve_tool_name("read"), ("Read".into(), true));
        assert_eq!(cat.resolve_tool_name("shell"), ("Bash".into(), true));
        assert_eq!(cat.resolve_tool_name("run_command"), ("Bash".into(), true));
        assert_eq!(cat.resolve_tool_name("edit"), ("Edit".into(), true));
        assert_eq!(cat.resolve_tool_name("write"), ("Write".into(), true));
        assert_eq!(cat.resolve_tool_name("glob"), ("Glob".into(), true));
        assert_eq!(cat.resolve_tool_name("grep"), ("Grep".into(), true));
        assert_eq!(cat.resolve_tool_name("webfetch"), ("WebFetch".into(), true));
        assert_eq!(cat.resolve_tool_name("websearch"), ("WebSearch".into(), true));
        assert_eq!(cat.resolve_tool_name("subagent"), ("Agent".into(), true));
        assert_eq!(cat.resolve_tool_name("question"), ("AskUserQuestion".into(), true));
        assert_eq!(cat.resolve_tool_name("skill"), ("Skill".into(), true));
        assert_eq!(
            cat.resolve_tool_name("MCP_GITHUB_LIST_ISSUES"),
            ("mcp__github__list_issues".into(), true)
        );
        // Never remap to an undeclared tool
        let limited = ClientToolCatalog::from_claude_request(&json!({
            "tools": [{ "name": "Read", "input_schema": { "type": "object", "properties": {} } }]
        }));
        assert_eq!(limited.resolve_tool_name("shell"), ("shell".into(), false));
    }

    #[test]
    fn normalizes_tool_inputs_for_claude_code_schemas() {
        let cat = claude_code_catalog();

        let mut bash = json!({ "command": "ls -la", "workdir": "/tmp/my'dir", "background": true });
        cat.normalize_tool_input("Bash", &mut bash);
        assert_eq!(
            bash,
            json!({ "command": "cd '/tmp/my'\\''dir' && ls -la", "run_in_background": true })
        );

        let mut edit = json!({
            "path": "src/main.rs",
            "oldString": "foo",
            "newString": "bar",
            "replaceAll": true,
            "extra": "drop"
        });
        cat.normalize_tool_input("Edit", &mut edit);
        assert_eq!(
            edit,
            json!({ "file_path": "src/main.rs", "old_string": "foo", "new_string": "bar", "replace_all": true })
        );

        let mut grep = json!({ "pattern": "TODO", "include": "*.rs", "caseSensitive": false, "limit": 50 });
        cat.normalize_tool_input("Grep", &mut grep);
        assert_eq!(
            grep,
            json!({ "pattern": "TODO", "glob": "*.rs", "-i": true, "head_limit": 50 })
        );

        let mut wf = json!({ "url": "https://example.com", "format": "markdown" });
        cat.normalize_tool_input("WebFetch", &mut wf);
        assert_eq!(wf["url"], "https://example.com");
        assert!(wf["prompt"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(wf.get("format").is_none());

        let mut agent = json!({ "agent": "explore", "description": "find files", "prompt": "go", "sessionID": "s1" });
        cat.normalize_tool_input("Agent", &mut agent);
        assert_eq!(agent["subagent_type"], "explore");
        assert_eq!(agent["resume"], "s1");

        let mut skill = json!({ "id": "my-skill" });
        cat.normalize_tool_input("Skill", &mut skill);
        assert_eq!(skill, json!({ "skill": "my-skill" }));

        let normalized_str = cat.normalize_tool_args_json("Read", "\"{\\\"path\\\":\\\"README.md\\\"}\"");
        assert_eq!(normalized_str, r#"{"file_path":"README.md"}"#);
    }

    #[test]
    fn sanitizes_tool_use_ids() {
        assert_eq!(sanitize_tool_use_id("call:123/abc", "msg1", 0), "call_123_abc");
        assert_eq!(sanitize_tool_use_id("", "msg:1", 2), "toolu_msg_1_2");
    }
}
