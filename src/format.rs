//! Small text helpers for messages: mention names, light Discord-style
//! markdown and local timestamps. No extra UI dependencies.

use crate::discord::Author;
use chrono::{DateTime, Local};
use eframe::egui::text::LayoutJob;
use eframe::egui::{Color32, FontFamily, FontId, Stroke, TextFormat};

const CODE_BG: Color32 = Color32::from_rgb(0x2b, 0x2d, 0x31);
const CODE_FG: Color32 = Color32::from_rgb(0xe3, 0xe5, 0xe9);

/// Replace `<@id>` / `<@!id>` with `@name` and turn custom emoji into `:name:`.
pub fn resolve_content(content: &str, mentions: &[Author]) -> String {
    let mut text = content.to_string();
    for mention in mentions {
        if mention.id.is_empty() {
            continue;
        }
        let name = mention.display_name();
        text = text.replace(&format!("<@{}>", mention.id), &format!("@{name}"));
        text = text.replace(&format!("<@!{}>", mention.id), &format!("@{name}"));
    }
    simplify_custom_emojis(&text)
}

fn simplify_custom_emojis(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let mut converted: Option<(String, usize)> = None;
        if let Some(end) = after.find('>') {
            let inside = &after[1..end];
            if let Some(body) = inside.strip_prefix("a:").or_else(|| inside.strip_prefix(':')) {
                if let Some((name, id)) = body.rsplit_once(':') {
                    if !name.is_empty() && !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) {
                        converted = Some((format!(":{name}:"), end + 1));
                    }
                }
            }
        }
        match converted {
            Some((emoji, consumed)) => {
                out.push_str(&emoji);
                rest = &after[consumed..];
            }
            None => {
                out.push('<');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Build a layout job with light markdown: **bold**, *italic*, __underline__,
/// ~~strike~~, `code` and fenced code blocks. Everything else stays plain.
pub fn content_job(text: &str, base_color: Color32, size: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let normal = base_format(base_color, size, false, false, false, false, false);
    let mut in_fence = false;
    let mut first_line = true;
    let mut code_lines: Vec<&str> = Vec::new();

    let flush_code = |job: &mut LayoutJob, lines: &mut Vec<&str>, first: &mut bool, normal: &TextFormat| {
        let block = lines.join("\n");
        if !*first {
            job.append("\n", 0.0, normal.clone());
        }
        let fmt = TextFormat {
            font_id: FontId::new((size - 0.5).max(10.0), FontFamily::Monospace),
            color: CODE_FG,
            background: CODE_BG,
            ..Default::default()
        };
        job.append(&block, 0.0, fmt);
        *first = false;
        lines.clear();
    };

    for line in text.split('\n') {
        if line.trim_start().starts_with("```") {
            if in_fence {
                flush_code(&mut job, &mut code_lines, &mut first_line, &normal);
                in_fence = false;
            } else {
                in_fence = true;
            }
            continue;
        }
        if in_fence {
            code_lines.push(line);
            continue;
        }
        if !first_line {
            job.append("\n", 0.0, normal.clone());
        }
        parse_inline(line, &mut job, base_color, size);
        first_line = false;
    }
    if in_fence && !code_lines.is_empty() {
        flush_code(&mut job, &mut code_lines, &mut first_line, &normal);
    }
    job
}

fn base_format(
    color: Color32,
    size: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
) -> TextFormat {
    let fg = if code {
        CODE_FG
    } else if bold {
        Color32::from_rgb(0xf2, 0xf3, 0xf5)
    } else {
        color
    };
    TextFormat {
        font_id: if code {
            FontId::new((size - 0.5).max(10.0), FontFamily::Monospace)
        } else {
            FontId::new(size, FontFamily::Proportional)
        },
        color: fg,
        background: if code { CODE_BG } else { Color32::TRANSPARENT },
        italics: italic && !code,
        underline: if underline { Stroke::new(1.2_f32, fg) } else { Stroke::NONE },
        strikethrough: if strike { Stroke::new(1.2_f32, fg) } else { Stroke::NONE },
        ..Default::default()
    }
}

fn flush_buf(
    job: &mut LayoutJob,
    buf: &mut String,
    base: Color32,
    size: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
) {
    if buf.is_empty() {
        return;
    }
    let fmt = base_format(base, size, bold, italic, underline, strike, code);
    job.append(buf, 0.0, fmt);
    buf.clear();
}

fn starts_marker(chars: &[char], i: usize, marker: &str) -> bool {
    let m: Vec<char> = marker.chars().collect();
    i + m.len() <= chars.len() && chars[i..i + m.len()] == m[..]
}

#[allow(clippy::too_many_arguments)]
fn parse_inline(line: &str, job: &mut LayoutJob, base: Color32, size: f32) {
    let chars: Vec<char> = line.chars().collect();
    let mut bold = false;
    let mut italic = false;
    let mut underline = false;
    let mut strike = false;
    let mut code = false;
    let mut buf = String::new();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if code {
            if c == '`' {
                flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, true);
                code = false;
            } else {
                buf.push(c);
            }
            i += 1;
            continue;
        }
        if c == '\\' && i + 1 < chars.len() {
            buf.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '`' {
            flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, false);
            code = true;
            i += 1;
            continue;
        }
        if starts_marker(&chars, i, "***") {
            flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, false);
            let next = !(bold && italic);
            bold = next;
            italic = next;
            i += 3;
            continue;
        }
        if starts_marker(&chars, i, "**") {
            flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, false);
            bold = !bold;
            i += 2;
            continue;
        }
        if starts_marker(&chars, i, "__") {
            flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, false);
            underline = !underline;
            i += 2;
            continue;
        }
        if starts_marker(&chars, i, "~~") {
            flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, false);
            strike = !strike;
            i += 2;
            continue;
        }
        if c == '*' {
            let prev = if i > 0 { chars[i - 1] } else { ' ' };
            let next = chars.get(i + 1).copied().unwrap_or(' ');
            if italic {
                if !prev.is_whitespace() {
                    flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, false);
                    italic = false;
                    i += 1;
                    continue;
                }
            } else if !next.is_whitespace() {
                flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, false);
                italic = true;
                i += 1;
                continue;
            }
        }
        if c == '_' {
            let prev = if i > 0 { chars[i - 1] } else { ' ' };
            let next = chars.get(i + 1).copied().unwrap_or(' ');
            if italic {
                if !prev.is_whitespace() {
                    flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, false);
                    italic = false;
                    i += 1;
                    continue;
                }
            } else if !next.is_whitespace() && !prev.is_alphanumeric() {
                flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, false);
                italic = true;
                i += 1;
                continue;
            }
        }
        buf.push(c);
        i += 1;
    }
    flush_buf(job, &mut buf, base, size, bold, italic, underline, strike, code);
}

/// Local time, for example `18:04`.
pub fn format_time(timestamp: &str) -> String {
    DateTime::parse_from_rfc3339(timestamp)
        .map(|dt| dt.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// Date divider label: Today, Yesterday or `December 16, 2026`.
pub fn day_label(timestamp: &str) -> String {
    let Ok(dt) = DateTime::parse_from_rfc3339(timestamp) else {
        return String::new();
    };
    let date = dt.with_timezone(&Local).date_naive();
    let today = Local::now().date_naive();
    if date == today {
        "Today".to_string()
    } else if today.pred_opt() == Some(date) {
        "Yesterday".to_string()
    } else {
        date.format("%B %d, %Y").to_string()
    }
}

pub fn short_text(text: &str, max_chars: usize) -> String {
    let line = text.replace(['\r', '\n'], " ");
    let mut out: String = line.chars().take(max_chars).collect();
    if line.chars().count() > max_chars {
        out.push('…');
    }
    out
}
