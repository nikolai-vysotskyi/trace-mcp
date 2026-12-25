// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace savings` — persistent token-savings report mirroring
//! `src/savings-report.ts`.

use std::fs;
use std::path::Path;

use serde_json::{json, Map, Value};

use super::paths::{format_iso_ms, json_number, raw_home_dir, Paths};

pub const OPUS_PRICE_MODEL: &str = "claude-opus-5-5";
pub const OPUS_PRICE_PER_MTOK_USD: f64 = 4.0;
pub const MIN_MEASURED_CALLS: i64 = 25;
pub const METHODOLOGY_URL: &str = "https://trace-mcp.com/perf/response-tokens/";

#[derive(Default, Clone)]
struct Measured {
    calls: i64,
    tokens_saved: i64,
    raw_tokens: i64,
    actual_tokens: i64,
}

fn resolve_model_input_price(model: &str) -> Option<f64> {
    let m = model.trim().to_ascii_lowercase();
    if m.is_empty() {
        return None;
    }
    if m.contains("fable") {
        return Some(if m.contains("fable-5-2") { 8.0 } else { 10.0 });
    }
    if m.contains("opus") {
        if m.contains("opus-5-5") {
            return Some(4.0);
        }
        if m.contains("opus-4-1") || m.contains("opus-4-2025") {
            return Some(15.0);
        }
        return Some(5.0);
    }
    if m.contains("sonnet") {
        return Some(if m.contains("sonnet-5") { 2.0 } else { 3.0 });
    }
    if m.contains("haiku") {
        return Some(if m.contains("haiku-5-5") { 0.5 } else { 1.0 });
    }
    if m.contains("gpt-4o-mini") {
        return Some(0.15);
    }
    if m.contains("gpt-4o") {
        return Some(2.5);
    }
    if m.contains("gpt-4.5") {
        return Some(75.0);
    }
    if m.contains("o3-mini") || m.contains("o1-mini") {
        return Some(1.1);
    }
    if m.contains("o1") || m.contains("o3") {
        return Some(15.0);
    }
    if m.contains("deepseek-r1") || m.contains("deepseek-reasoner") {
        return Some(0.55);
    }
    if m.contains("deepseek") {
        return Some(0.27);
    }
    if m.contains("gemini") && m.contains("flash") {
        return Some(0.075);
    }
    if m.contains("gemini") && m.contains("pro") {
        return Some(1.25);
    }
    if m.contains("glm") && m.contains("flash") {
        return Some(0.1);
    }
    if m.contains("glm") {
        return Some(1.0);
    }
    None
}

fn detect_active_model() -> (String, f64, &'static str) {
    let env_model = std::env::var("TRACE_SAVINGS_MODEL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("TRACE_MODEL")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
    if let Some(model) = env_model {
        let trimmed = model.trim();
        if let Some(price) = resolve_model_input_price(trimmed) {
            return (trimmed.to_string(), price, "detected");
        }
    }
    (
        OPUS_PRICE_MODEL.to_string(),
        OPUS_PRICE_PER_MTOK_USD,
        "reference",
    )
}

fn reduction_pct(saved: i64, baseline: i64) -> f64 {
    if baseline > 0 {
        ((saved as f64 / baseline as f64) * 1000.0).round() / 10.0
    } else {
        0.0
    }
}

fn usd_for(tokens_saved: i64, price_per_mtok: f64) -> f64 {
    ((tokens_saved as f64 / 1_000_000.0) * price_per_mtok * 100.0).round() / 100.0
}

fn measured_from(value: Option<&Value>) -> Measured {
    let Some(obj) = value.and_then(Value::as_object) else {
        return Measured::default();
    };
    Measured {
        calls: obj.get("calls").and_then(Value::as_i64).unwrap_or(0),
        tokens_saved: obj.get("tokens_saved").and_then(Value::as_i64).unwrap_or(0),
        raw_tokens: obj.get("raw_tokens").and_then(Value::as_i64).unwrap_or(0),
        actual_tokens: obj
            .get("actual_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0),
    }
}

fn to_non_neg_int(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_f64()
            .map(|v| {
                if v.is_finite() && v > 0.0 {
                    v.trunc() as i64
                } else {
                    0
                }
            })
            .unwrap_or(0),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .map(|v| {
                if v.is_finite() && v > 0.0 {
                    v.trunc() as i64
                } else {
                    0
                }
            })
            .unwrap_or(0),
        _ => 0,
    }
}

fn round_non_neg(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_f64()
            .map(|v| {
                if v.is_finite() && v > 0.0 {
                    v.round() as i64
                } else {
                    0
                }
            })
            .unwrap_or(0),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .map(|v| {
                if v.is_finite() && v > 0.0 {
                    v.round() as i64
                } else {
                    0
                }
            })
            .unwrap_or(0),
        _ => 0,
    }
}

struct PackSummary {
    attempts: i64,
    passed: bool,
    failed: bool,
}

fn read_pack_summary(path: &Path) -> Option<PackSummary> {
    let text = fs::read_to_string(path).ok()?;
    let parsed: Value = serde_json::from_str(&text).ok()?;
    let obj = parsed.as_object()?;
    let attempts = to_non_neg_int(obj.get("attempts").or_else(|| obj.get("attempt")));
    let last = obj.get("lastResult").and_then(Value::as_object);
    let has_result = last.is_some();
    let ok = last
        .and_then(|o| o.get("ok"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(PackSummary {
        attempts,
        passed: has_result && ok,
        failed: has_result && !ok && attempts > 0,
    })
}

fn read_pack_summaries(dir: &Path) -> Vec<PackSummary> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Some(summary) = read_pack_summary(&path) {
            out.push(summary);
        }
    }
    out
}

/// App-only value block mirrored from `src/value-metrics.ts`. Numbers come
/// from the persistent savings store and `task_packs/*.json`.
fn build_value_metrics(store: Option<&Value>, packs_dir: &Path) -> Value {
    let measured_tokens = round_non_neg(
        store
            .and_then(|s| s.get("measured"))
            .and_then(|m| m.get("tokens_saved")),
    );
    let estimated_tokens = round_non_neg(store.and_then(|s| s.get("total_tokens_saved")));
    let measured_calls = round_non_neg(
        store
            .and_then(|s| s.get("measured"))
            .and_then(|m| m.get("calls")),
    );

    let mut rows: Vec<(String, i64, i64)> = Vec::new();
    let mut per_tool_total: i64 = 0;
    if let Some(per_tool) = store
        .and_then(|s| s.get("per_tool"))
        .and_then(Value::as_object)
    {
        for (tool, rec) in per_tool {
            let calls = to_non_neg_int(rec.get("calls"));
            let tokens_saved = round_non_neg(rec.get("tokens_saved"));
            if calls == 0 && tokens_saved == 0 {
                continue;
            }
            per_tool_total += tokens_saved;
            rows.push((tool.clone(), calls, tokens_saved));
        }
    }
    rows.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.0.cmp(&b.0))
    });
    let per_tool_rows: Vec<Value> = rows
        .iter()
        .map(|(tool, calls, tokens_saved)| {
            let share_pct = if per_tool_total > 0 {
                ((*tokens_saved as f64 / per_tool_total as f64) * 1000.0).round() / 10.0
            } else {
                0.0
            };
            json!({
                "tool": tool,
                "calls": calls,
                "tokens_saved": tokens_saved,
                "share_pct": json_number(share_pct),
            })
        })
        .collect();

    let packs = read_pack_summaries(packs_dir);
    let packs_verified = packs
        .iter()
        .filter(|p| p.attempts > 0 || p.passed || p.failed)
        .count();
    let verify_passed = packs.iter().filter(|p| p.passed).count();
    let verify_failed = packs.iter().filter(|p| p.failed).count();
    let verify_attempts: i64 = packs.iter().map(|p| p.attempts).sum();

    json!({
        "measured_tokens_saved": measured_tokens,
        "estimated_tokens_saved": estimated_tokens,
        "measured_calls": measured_calls,
        "packs_used": packs.len(),
        "packs_verified": packs_verified,
        "verify_passed": verify_passed,
        "verify_failed": verify_failed,
        "verify_attempts": verify_attempts,
        "per_tool": per_tool_rows,
    })
}

fn detect_redirect_active() -> bool {
    let home = raw_home_dir();
    for dir in [".claude", ".claw"] {
        let path = home.join(dir).join("settings.json");
        if let Ok(text) = fs::read_to_string(&path) {
            if text.contains("trace-mcp-guard") {
                return true;
            }
        }
    }
    false
}

fn window_start(now_ms: i64, days: i64) -> String {
    let start = now_ms - (days - 1) * 86_400_000;
    format_iso_ms(start)[..10].to_string()
}

fn period_json(
    id: &str,
    days: Option<i64>,
    m: &Measured,
    tracked: bool,
    price: f64,
    partial: bool,
    tracked_from: Option<&str>,
) -> Value {
    json!({
        "id": id,
        "days": days,
        "enough_data": tracked && m.calls >= MIN_MEASURED_CALLS,
        "tracked": tracked,
        "partial": partial,
        "tracked_from": tracked_from,
        "calls": m.calls,
        "baseline_tokens": m.raw_tokens,
        "response_tokens": m.actual_tokens,
        "tokens_saved": m.tokens_saved,
        "reduction_pct": json_number(reduction_pct(m.tokens_saved, m.raw_tokens)),
        "usd_saved": json_number(usd_for(m.tokens_saved, price)),
    })
}

/// Build the JSON report from `<data_dir>/savings.json`.
pub fn build_savings_report(paths: &Paths, include_daily: bool, include_value: bool) -> Value {
    let store: Option<Value> = fs::read_to_string(&paths.savings_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .filter(|v| v.get("version").and_then(Value::as_u64) == Some(1));

    let measured = measured_from(store.as_ref().and_then(|s| s.get("measured")));
    let total_calls = store
        .as_ref()
        .and_then(|s| s.get("total_calls"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let first_session = store
        .as_ref()
        .and_then(|s| s.get("first_session"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let (price_model, price, model_source) = detect_active_model();
    let redirect_active = detect_redirect_active();

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let as_of = format_iso_ms(now_ms)[..10].to_string();

    let mut daily: Vec<(String, Measured)> = Vec::new();
    if let Some(map) = store
        .as_ref()
        .and_then(|s| s.get("measured_daily"))
        .and_then(Value::as_object)
    {
        for (date, value) in map {
            daily.push((date.clone(), measured_from(Some(value))));
        }
        daily.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let tracked = !daily.is_empty();
    let daily_since = daily.first().map(|(d, _)| d.clone());

    let sum_window = |days: i64| -> Measured {
        let start = window_start(now_ms, days);
        let mut acc = Measured::default();
        for (date, m) in &daily {
            if date.as_str() < start.as_str() {
                continue;
            }
            acc.calls += m.calls;
            acc.tokens_saved += m.tokens_saved;
            acc.raw_tokens += m.raw_tokens;
            acc.actual_tokens += m.actual_tokens;
        }
        acc
    };

    let make_window = |id: &str, days: i64| -> Value {
        let start = window_start(now_ms, days);
        let partial = tracked
            && daily_since
                .as_ref()
                .is_some_and(|since| since.as_str() > start.as_str());
        let m = sum_window(days);
        period_json(
            id,
            Some(days),
            &m,
            tracked,
            price,
            partial,
            daily_since.as_deref(),
        )
    };

    let periods = vec![
        make_window("7d", 7),
        make_window("30d", 30),
        make_window("90d", 90),
        period_json(
            "all",
            None,
            &measured,
            true,
            price,
            false,
            daily_since.as_deref(),
        ),
    ];

    let base = json!({
        "calls": measured.calls,
        "unmeasured_calls": (total_calls - measured.calls).max(0),
        "baseline_tokens": measured.raw_tokens,
        "response_tokens": measured.actual_tokens,
        "tokens_saved": measured.tokens_saved,
        "reduction_pct": json_number(reduction_pct(measured.tokens_saved, measured.raw_tokens)),
        "usd_saved": json_number(usd_for(measured.tokens_saved, price)),
        "usd_saved_floor": json_number(usd_for(measured.tokens_saved, price)),
        "price_model": price_model,
        "price_per_mtok_usd": json_number(price),
        "model_source": model_source,
        "since": first_session,
        "methodology_url": METHODOLOGY_URL,
        "redirect_active": redirect_active,
        "periods": periods,
        "daily": if include_daily {
            daily
                .iter()
                .map(|(date, m)| {
                    json!({
                        "date": date,
                        "calls": m.calls,
                        "baseline_tokens": m.raw_tokens,
                        "response_tokens": m.actual_tokens,
                        "tokens_saved": m.tokens_saved,
                        "reduction_pct": json_number(reduction_pct(m.tokens_saved, m.raw_tokens)),
                    })
                })
                .collect::<Vec<Value>>()
        } else {
            Vec::new()
        },
        "daily_since": if include_daily {
            daily
                .first()
                .map(|(d, _)| Value::String(d.clone()))
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        },
        "as_of": as_of,
        "min_measured_calls": MIN_MEASURED_CALLS,
    });

    let mut out = base;
    if let Value::Object(map) = &mut out {
        if include_value {
            map.insert(
                "value".into(),
                build_value_metrics(store.as_ref(), &paths.home.join("task_packs")),
            );
        }
        if measured.calls < MIN_MEASURED_CALLS {
            map.insert("enough_data".into(), Value::Bool(false));
            let unmeasured = (total_calls - measured.calls).max(0);
            let reason = if total_calls > measured.calls {
                format!(
                    "Not enough measured calls yet ({} of {}). {} earlier calls were recorded before responses were measured and are not counted.",
                    measured.calls, MIN_MEASURED_CALLS, unmeasured
                )
            } else {
                format!(
                    "Not enough measured calls yet ({} of {}). Use trace-mcp from your agent for a while and check back.",
                    measured.calls, MIN_MEASURED_CALLS
                )
            };
            map.insert("reason".into(), Value::String(reason));
        } else {
            map.insert("enough_data".into(), Value::Bool(true));
        }
        // Keep a stable key order similar to the TS object literal.
        let ordered_keys = [
            "enough_data",
            "calls",
            "unmeasured_calls",
            "baseline_tokens",
            "response_tokens",
            "tokens_saved",
            "reduction_pct",
            "usd_saved",
            "usd_saved_floor",
            "price_model",
            "price_per_mtok_usd",
            "model_source",
            "since",
            "methodology_url",
            "redirect_active",
            "periods",
            "daily",
            "daily_since",
            "as_of",
            "min_measured_calls",
            "value",
            "reason",
        ];
        let mut ordered = Map::new();
        for key in ordered_keys {
            if let Some(value) = map.get(key) {
                ordered.insert(key.to_string(), value.clone());
            }
        }
        *map = ordered;
    }
    out
}

fn fmt_int(n: i64) -> String {
    let neg = n < 0;
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    let out: String = out.chars().rev().collect();
    if neg {
        format!("-{out}")
    } else {
        out
    }
}

pub fn format_savings_report(r: &Value) -> String {
    let enough = r["enough_data"].as_bool().unwrap_or(false);
    if !enough {
        return format!(
            "Token savings: not enough data yet.\n  {}\n  Method: {}",
            r["reason"].as_str().unwrap_or(""),
            r["methodology_url"].as_str().unwrap_or(METHODOLOGY_URL)
        );
    }
    let calls = r["calls"].as_i64().unwrap_or(0);
    let baseline = r["baseline_tokens"].as_i64().unwrap_or(0);
    let response = r["response_tokens"].as_i64().unwrap_or(0);
    let saved = r["tokens_saved"].as_i64().unwrap_or(0);
    let reduction = r["reduction_pct"].as_f64().unwrap_or(0.0);
    let usd = r["usd_saved"].as_f64().unwrap_or(0.0);
    let price = r["price_per_mtok_usd"].as_f64().unwrap_or(0.0);
    let model = r["price_model"].as_str().unwrap_or(OPUS_PRICE_MODEL);
    let since = r["since"]
        .as_str()
        .map(|s| format!(" since {}", s.get(0..10).unwrap_or(s)))
        .unwrap_or_default();
    let price_explanation = if r["model_source"].as_str() == Some("detected") {
        format!(
            "\"At least\": dollars priced at detected {model} (${:.2}/Mtok input)",
            price
        )
    } else {
        format!(
            "\"At least\": dollars priced at the Opus reference rate {model} (${:.2}/Mtok input)",
            price
        )
    };

    let mut lines = vec![
        format!(
            "Token savings{since}: {reduction}% fewer input tokens — at least {} tokens (~${:.2} at {model} ${:.2}/Mtok input)",
            fmt_int(saved),
            usd,
            price
        ),
        format!(
            "  {} measured tool calls: {} tokens returned against a {}-token file-reading baseline — {}% less.",
            fmt_int(calls),
            fmt_int(response),
            fmt_int(baseline),
            reduction
        ),
    ];
    if let Some(periods) = r["periods"].as_array() {
        for p in periods {
            if p["id"].as_str() == Some("all") {
                continue;
            }
            if p["tracked"].as_bool() == Some(true) && p["enough_data"].as_bool() == Some(true) {
                let days = p["days"].as_i64().unwrap_or(0);
                let mut line = format!(
                    "  Last {days} days: {}% fewer input tokens (at least {} tokens, ~${:.2}).",
                    p["reduction_pct"],
                    fmt_int(p["tokens_saved"].as_i64().unwrap_or(0)),
                    p["usd_saved"].as_f64().unwrap_or(0.0)
                );
                if p["partial"].as_bool() == Some(true) {
                    if let Some(from) = p["tracked_from"].as_str() {
                        line.push_str(&format!(
                            " Daily tracking began {from}, so this window is partial."
                        ));
                    }
                }
                lines.push(line);
            }
        }
        for p in periods {
            if p["id"].as_str() == Some("all") {
                continue;
            }
            if p["tracked"].as_bool() == Some(true)
                && p["partial"].as_bool() == Some(true)
                && p["enough_data"].as_bool() != Some(true)
            {
                lines.push(format!(
                    "  Last {} days: daily tracking began {} — {} measured calls recorded so far; earlier calls are in the all-time figure above, not broken down by day.",
                    p["days"],
                    p["tracked_from"].as_str().unwrap_or(""),
                    fmt_int(p["calls"].as_i64().unwrap_or(0))
                ));
            }
        }
    }
    lines.push(format!(
        "  {price_explanation}; baseline is estimated, responses use chars/4 (~0.25 tokens/char; harness ratio spread 0.220–0.368)."
    ));
    let unmeasured = r["unmeasured_calls"].as_i64().unwrap_or(0);
    if unmeasured > 0 {
        lines.push(format!(
            "  {} calls are excluded — recorded before their responses were measured.",
            fmt_int(unmeasured)
        ));
    }
    if r["redirect_active"].as_bool() != Some(true) {
        lines.push(
            "  Without the PreToolUse redirect hook this is a floor: agents still read files directly. Run `trace-mcp setup-hooks --global` to close the loop."
                .to_string(),
        );
    }
    lines.push(format!(
        "  Method: {}",
        r["methodology_url"].as_str().unwrap_or(METHODOLOGY_URL)
    ));
    lines.join("\n")
}

pub fn run(paths: &Paths, json_output: bool) -> i32 {
    let report = build_savings_report(paths, false, false);
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
        );
    } else {
        println!("{}", format_savings_report(&report));
    }
    let _ = Path::new(".");
    0
}
