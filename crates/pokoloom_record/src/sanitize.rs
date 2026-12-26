#![forbid(unsafe_code)]

use std::{fs, path::Path};

const ALLOWED_MANIFEST_ERRORS: &[&str] = &[
    "WRITE_FAILED",
    "FINALIZE_TIMEOUT",
    "RECORDER_IO",
    "RECORDER_SLOW_DISK",
    "EVENT_LOG_FAULT",
    "SOURCE_LOST",
    "NO_FRAMES",
    "SESSION_FAILED",
    "UNCONFIRMED_RELEASE",
    "MANIFEST_COMMIT_FAILED",
    "COMMAND_REJECTED",
    "ACTION_SKIPPED",
    "INTERRUPTED",
    "STOP_REQUESTED",
    "INPUT_DISCONNECTED",
    "INPUT_FAULT",
    "INPUT_UNREADABLE",
    "INPUT_CONNECT_FAILED",
];

pub fn sanitize_manifest_error(value: Option<&str>) -> Option<String> {
    value.map(|text| {
        if ALLOWED_MANIFEST_ERRORS.contains(&text) {
            text.to_owned()
        } else {
            "WRITE_FAILED".to_owned()
        }
    })
}

/// Maps the first whitespace-delimited token of an arbitrary user input line to
/// a whitelisted safe command label so untrusted tokens (such as serial port
/// names or paths) are never written to `events.jsonl`.
pub fn safe_command_label(raw: &str) -> &'static str {
    match raw.split_whitespace().next().unwrap_or("") {
        "status" => "status",
        "steer" => "steer",
        "pan" => "pan",
        "nudge" => "nudge",
        "tap-place" => "tap-place",
        "wait" => "wait",
        "stop" => "stop",
        "quit" => "quit",
        _ => "unknown",
    }
}

/// Returns host-identifying path strings to forbid in exported logs.
/// Bare single-segment relative names (e.g. `out`, `action`, `frame`) are
/// resolved to absolute host paths instead of being matched as raw substrings,
/// preventing false positives against JSON schema keys.
pub fn forbidden_host_paths(paths: &[&Path]) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |candidate: String| {
        if !candidate.is_empty() && !out.contains(&candidate) {
            out.push(candidate);
        }
    };
    for path in paths {
        let raw = path.to_string_lossy().to_string();
        if raw.contains('/') || raw.contains('\\') || path.is_absolute() {
            push_unique(raw);
        }
        let resolved = fs::canonicalize(path).ok().or_else(|| {
            std::env::current_dir().ok().map(|cwd| {
                if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    cwd.join(path)
                }
            })
        });
        if let Some(abs) = resolved {
            let text = abs.to_string_lossy().to_string();
            let stripped = text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned();
            push_unique(stripped);
        }
    }
    out
}

pub fn assert_sanitized(text: &str, forbidden: &[&str]) -> Result<(), &'static str> {
    if text.chars().any(|c| c < ' ' && c != '\n') {
        return Err("control character");
    }
    let lower = text.to_ascii_lowercase();
    for token in forbidden {
        if !token.is_empty() && lower.contains(&token.to_ascii_lowercase()) {
            return Err("forbidden value");
        }
    }
    if text.contains("\\\\") {
        return Err("path or device marker");
    }
    for marker in [
        "/dev/",
        "/users/",
        "/home/",
        "/tmp/",
        "/var/",
        "\\users\\",
        "\\?\\",
        "usb#vid_",
        "ttyusb",
        "ttyacm",
    ] {
        if lower.contains(marker) {
            return Err("path or device marker");
        }
    }
    let bytes = text.as_bytes();
    for i in 1..bytes.len() {
        if bytes[i - 1].is_ascii_alphabetic()
            && bytes[i] == b':'
            && bytes.get(i + 1).is_some_and(|x| *x == b'\\' || *x == b'/')
        {
            return Err("absolute path");
        }
    }
    if contains_serial_marker(&lower) {
        return Err("serial marker");
    }
    if contains_private_ipv4(&lower) || contains_link_local_ipv6(&lower) {
        return Err("private network address");
    }
    for marker in [
        "token=",
        "api_key=",
        "apikey=",
        "password=",
        "secret=",
        "authorization:",
        "cu.usb",
        "tty.usb",
    ] {
        if lower.contains(marker) {
            return Err("credential or device marker");
        }
    }
    if contains_bearer_marker(&lower) {
        return Err("credential or device marker");
    }
    Ok(())
}

fn contains_private_ipv4(text: &str) -> bool {
    let bytes = text.as_bytes();
    for start in 0..bytes.len() {
        if !bytes[start].is_ascii_digit() || (start > 0 && bytes[start - 1].is_ascii_alphanumeric())
        {
            continue;
        }
        let mut end = start;
        while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
            end += 1;
        }
        let token = text[start..end].trim_end_matches('.');
        let parts: Vec<_> = token.split('.').collect();
        if parts.len() != 4
            || parts
                .iter()
                .any(|part| part.is_empty() || part.len() > 3 || part.parse::<u8>().is_err())
        {
            continue;
        }
        let a = parts[0].parse::<u8>().unwrap();
        let b = parts[1].parse::<u8>().unwrap();
        if a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) {
            return true;
        }
    }
    false
}

fn contains_bearer_marker(text: &str) -> bool {
    let marker = "bearer ";
    let mut offset = 0;
    while let Some(relative) = text[offset..].find(marker) {
        let index = offset + relative;
        if index == 0 || !text.as_bytes()[index - 1].is_ascii_alphanumeric() {
            return true;
        }
        offset = index + marker.len();
    }
    false
}

fn contains_link_local_ipv6(text: &str) -> bool {
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(5) {
        if i > 0 && bytes[i - 1].is_ascii_hexdigit() {
            continue;
        }
        if !bytes[i..].starts_with(b"fe")
            || bytes.get(i + 4) != Some(&b':')
            || !bytes
                .get(i + 5)
                .is_some_and(|b| *b == b':' || b.is_ascii_hexdigit())
            || !bytes[i..i + 4].iter().all(u8::is_ascii_hexdigit)
        {
            continue;
        }
        let Ok(hextet) = u16::from_str_radix(&text[i..i + 4], 16) else {
            continue;
        };
        if (0xfe80..=0xfebf).contains(&hextet) {
            return true;
        }
    }
    false
}

fn contains_serial_marker(text: &str) -> bool {
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(3) {
        if bytes[i..].starts_with(b"com") && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let mut j = i + 3;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 3 && (j == bytes.len() || !bytes[j].is_ascii_alphanumeric()) {
                return true;
            }
        }
    }
    false
}

pub fn assert_sanitized_jsonl(text: &str, forbidden: &[&str]) -> Result<(), &'static str> {
    if text.contains('\n') || text.contains('\r') {
        return Err("newline in jsonl");
    }
    assert_sanitized(text, forbidden)
}
