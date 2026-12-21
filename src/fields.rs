pub const TOKEN_FIELDS: &[&str] = &[
    "action",
    "code",
    "engine",
    "error_type",
    "kind",
    "method",
    "mode",
    "reason",
    "rejection_reason",
    "result",
    "severity",
    "source",
    "stage",
    "state",
    "trigger",
    "user_role_source",
];
pub const NUMBER_FIELDS: &[&str] = &[
    "assistant_count",
    "attachment_count",
    "attempt",
    "bytes",
    "changed_count",
    "clickable_image_candidates",
    "clipboard_sequence",
    "code",
    "count",
    "cpu_count",
    "dropped_count",
    "duration_ms",
    "elapsed_ms",
    "error_count",
    "exit_code",
    "file_count",
    "generation",
    "height",
    "image_bytes",
    "image_encoding_ms",
    "image_height",
    "image_width",
    "inter_threads",
    "interval_ms",
    "intra_threads",
    "lag_ms",
    "line_number",
    "pending_count",
    "private_memory_bytes",
    "process_cpu_percent",
    "process_cpu_seconds",
    "process_memory_bytes",
    "progress",
    "prompt_length",
    "queue_size",
    "renderer_cpu_percent",
    "renderer_cpu_seconds",
    "renderer_memory_bytes",
    "renderer_pid",
    "renderer_private_memory_bytes",
    "response_count",
    "selected_file_count",
    "severity",
    "size_bytes",
    "system_memory_available_bytes",
    "system_memory_load_percent",
    "system_memory_total_bytes",
    "text_length",
    "threads",
    "timeout_ms",
    "user_count",
    "user_role_candidates",
    "width",
    "write_failures",
];
pub const BOOL_FIELDS: &[&str] = &[
    "accepted",
    "active",
    "assistant_identity_new",
    "auto_submit",
    "background",
    "busy",
    "cancelled",
    "changed",
    "copy_response",
    "enabled",
    "followup",
    "fresh",
    "game_mode_enabled",
    "gpu_enabled",
    "has_identity",
    "has_image",
    "has_response",
    "has_text",
    "last_user_matches_request",
    "late",
    "loading",
    "main_window_visible",
    "minimized",
    "monitoring_enabled",
    "nvidia_fix_enabled",
    "ocr_enabled",
    "ok",
    "pending",
    "ready",
    "request_user_bound",
    "response_pending",
    "response_user_matches_request",
    "stable",
    "stale",
    "submitted",
    "success",
    "verified",
    "visible",
];

use serde_json::{json, Value};
pub const LOG: &str = "gpttranslator.jsonl";
pub const OLD: &str = "gamer-translator.jsonl";
pub const LEVELS: [&str; 5] = ["DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"];
pub fn valid(s: &str, n: usize) -> bool {
    !s.is_empty()
        && s.len() <= n
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}
pub fn metadata(raw: &Value) -> Value {
    let mut result = json!({});
    if let Some(fields) = raw.as_object() {
        for (k, v) in fields {
            let key = k.as_str();
            let token = v.as_str().is_some_and(|s| {
                valid(s, 64)
                    && match key {
                        "user_role_source" => matches!(
                            s,
                            "none"
                                | "message_author"
                                | "user_bubble"
                                | "conversation_role"
                                | "aria_role"
                                | "heading_role"
                                | "role_conflict"
                        ),
                        "rejection_reason" => matches!(
                            s,
                            "none"
                                | "request_user_unbound"
                                | "last_user_mismatch"
                                | "response_user_mismatch"
                                | "assistant_identity_old"
                                | "assistant_text_missing"
                                | "assistant_text_transient"
                                | "assistant_pending"
                        ),
                        _ => true,
                    }
            });
            if (BOOL_FIELDS.contains(&key) && v.is_boolean())
                || (NUMBER_FIELDS.contains(&key) && v.as_f64().is_some_and(|n| n.abs() <= 1e18))
                || (TOKEN_FIELDS.contains(&key) && token)
            {
                result[k] = v.clone();
            }
        }
    }
    result
}
pub fn filename(base: &str, n: u8) -> String {
    if n == 0 {
        base.to_string()
    } else {
        format!("{base}.{n}")
    }
}
