//! Local homework grading:
//! - Reading: free SenseVoice ASR (`crate::asr`) + local English word alignment.
//! - Arithmetic & Dictation: user-configured OpenAI-compatible vision model + local verification.
//!
//! Never carries Trello credentials.
use anyhow::{Context, Result};
use base64::Engine as _;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::Read, time::Duration};

#[path = "homework_image.rs"]
mod pencil_image;

const AI_CONFIG_KEY: &str = "homework-ai";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConfig {
    pub url: String,
    pub token: String,
    pub model: String,
}

pub fn load_ai_config() -> Result<Option<AiConfig>> {
    match crate::credential_store::get(AI_CONFIG_KEY)? {
        Some(raw) => Ok(Some(
            serde_json::from_str(&raw).context("AI 模型配置已损坏，请重新保存")?,
        )),
        None => Ok(None),
    }
}

pub fn is_valid_ai_config(config: &AiConfig) -> bool {
    normalize_base_url(&config.url).is_ok()
        && !config.token.trim().is_empty()
        && config.token.trim().len() <= 2048
        && !config.model.trim().is_empty()
        && config.model.trim().len() <= 200
}

pub fn has_valid_ai_config() -> bool {
    load_ai_config()
        .ok()
        .flatten()
        .is_some_and(|c| is_valid_ai_config(&c))
}

pub fn save_ai_config(url: &str, token: &str, model: &str) -> Result<Value> {
    let url = normalize_base_url(url)?;
    let model = model.trim().to_owned();
    anyhow::ensure!(
        !model.is_empty() && model.len() <= 200,
        "请填写有效的模型名称"
    );
    let token = token.trim();
    let final_token = if token.is_empty() {
        load_ai_config()?
            .map(|c| c.token)
            .filter(|t| !t.is_empty())
            .context("请填写 API Token")?
    } else {
        anyhow::ensure!(token.len() <= 2048, "API Token 过长");
        token.to_owned()
    };
    let config = AiConfig {
        url,
        token: final_token,
        model,
    };
    crate::credential_store::set(AI_CONFIG_KEY, &serde_json::to_string(&config)?)?;
    Ok(json!({
        "configured": true,
        "url": config.url,
        "model": config.model,
        "has_token": true,
    }))
}

pub fn clear_ai_config() -> Result<Value> {
    crate::credential_store::remove(AI_CONFIG_KEY)?;
    Ok(json!({
        "configured": false,
        "url": "",
        "model": "",
        "has_token": false,
    }))
}

fn normalize_base_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    anyhow::ensure!(!trimmed.is_empty(), "请填写模型接口 URL");
    let parsed = url::Url::parse(trimmed).context("模型接口 URL 格式无效")?;
    anyhow::ensure!(
        matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some(),
        "模型接口 URL 必须以 http:// 或 https:// 开头"
    );
    Ok(trimmed.to_owned())
}

fn chat_completions_endpoint(base: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/chat/completions")
    }
}

fn models_endpoint(base: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    let root = trimmed
        .strip_suffix("/chat/completions")
        .unwrap_or(trimmed);
    format!("{root}/models")
}

pub fn fetch_models(url: &str, token: &str) -> Result<Vec<String>> {
    let base = normalize_base_url(url)?;
    let token = token.trim();
    let final_token = if token.is_empty() {
        load_ai_config()
            .ok()
            .flatten()
            .map(|c| c.token)
            .unwrap_or_default()
    } else {
        token.to_owned()
    };
    let endpoint = models_endpoint(&base);
    let mut req = client()?
        .get(&endpoint)
        .header("Accept", "application/json");
    if !final_token.is_empty() {
        req = req.bearer_auth(&final_token);
    }
    let response = req
        .send()
        .map_err(|_| anyhow::anyhow!("拉取模型列表失败或超时，请检查 URL 和网络"))?;
    let status = response.status();
    let mut bytes = Vec::new();
    response
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .context("读取模型列表响应失败")?;
    anyhow::ensure!(bytes.len() <= 4 * 1024 * 1024, "模型列表响应过大");
    let value: Value = serde_json::from_slice(&bytes).context("模型列表返回格式错误")?;
    if !status.is_success() {
        let detail = value["error"]["message"]
            .as_str()
            .or_else(|| value["message"].as_str())
            .or_else(|| value["error"].as_str())
            .unwrap_or("服务返回错误");
        anyhow::bail!("拉取模型失败（HTTP {}）：{}", status.as_u16(), detail);
    }
    let mut models: Vec<String> = value["data"]
        .as_array()
        .context("模型列表缺少 data 字段")?
        .iter()
        .filter_map(|item| item["id"].as_str().map(str::trim))
        .filter(|id| !id.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    models.sort();
    models.dedup();
    anyhow::ensure!(!models.is_empty(), "接口未返回任何可用模型");
    Ok(models)
}

pub fn verify_ai_config(url: &str, token: &str, model: &str) -> Result<()> {
    let base = normalize_base_url(url)?;
    let model = model.trim();
    anyhow::ensure!(
        !model.is_empty() && model.len() <= 200,
        "请填写有效的模型名称"
    );
    let token = token.trim();
    let final_token = if token.is_empty() {
        load_ai_config()?
            .map(|c| c.token)
            .filter(|t| !t.is_empty())
            .context("请填写 API Token")?
    } else {
        anyhow::ensure!(token.len() <= 2048, "API Token 过长");
        token.to_owned()
    };
    let endpoint = chat_completions_endpoint(&base);
    let body = json!({
        "model": model,
        "max_tokens": 1,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let response = crate::http::client()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()?
        .post(&endpoint)
        .bearer_auth(&final_token)
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .map_err(|_| anyhow::anyhow!("模型校验连接失败或超时，请检查接口 URL 和网络"))?;
    let status = response.status();
    if !status.is_success() {
        let mut bytes = Vec::new();
        let _ = response.take(64 * 1024).read_to_end(&mut bytes);
        let detail = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| {
                v["error"]["message"]
                    .as_str()
                    .or_else(|| v["message"].as_str())
                    .or_else(|| v["error"].as_str())
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| "接口或模型不可用".to_owned());
        anyhow::bail!("模型校验失败（HTTP {}）：{}", status.as_u16(), detail);
    }
    Ok(())
}

fn client() -> Result<Client> {
    Ok(crate::http::client()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

pub fn review(v: &Value, bytes: Vec<u8>, mime: &str) -> Result<Value> {
    review_images(v, vec![(bytes, mime.to_owned())])
}

pub fn review_images(v: &Value, uploads: Vec<(Vec<u8>, String)>) -> Result<Value> {
    let kind = v["kind"].as_str().unwrap_or_default();
    anyhow::ensure!(
        matches!(kind, "arithmetic" | "dictation" | "reading"),
        "不支持此作业类型"
    );
    if kind == "reading" {
        anyhow::ensure!(uploads.len() == 1, "请提交一段朗读录音");
        let (bytes, mime) = uploads.into_iter().next().unwrap();
        let reference = v["reference"].as_str().unwrap_or_default().trim();
        anyhow::ensure!(
            !reference.is_empty() && reference.len() <= 30000,
            "请补全有效的英文原文"
        );
        let asr = crate::asr::transcribe(bytes, &mime)?;
        let transcript = asr["text"].as_str().unwrap_or_default().trim();
        return Ok(grade_reading(reference, transcript));
    }
    let config = load_ai_config()?
        .context("请先在「设置（⌘,）→ 作业」中配置视觉大模型（URL、Token、模型）")?;
    review_vision_with(&config, v, uploads)
}

fn review_vision_with(
    config: &AiConfig,
    v: &Value,
    uploads: Vec<(Vec<u8>, String)>,
) -> Result<Value> {
    let kind = v["kind"].as_str().unwrap_or_default();
    anyhow::ensure!(
        matches!(kind, "arithmetic" | "dictation"),
        "不支持此作业类型"
    );
    anyhow::ensure!(
        !uploads.is_empty() && uploads.len() <= 2,
        "请提交1至2张作业图片"
    );
    let words: Vec<String> = if kind == "dictation" {
        let raw = v["words"].as_str().unwrap_or_default().trim();
        anyhow::ensure!(
            !raw.is_empty() && raw.len() <= 15000,
            "请补全有效的听写词表"
        );
        parse_word_list(raw)
    } else {
        Vec::new()
    };
    if kind == "dictation" {
        anyhow::ensure!(!words.is_empty(), "请补全有效的听写词表");
    }

    let mut data_urls = Vec::with_capacity(uploads.len());
    for (bytes, mime) in uploads {
        anyhow::ensure!(
            !bytes.is_empty() && bytes.len() <= 10 * 1024 * 1024,
            "附件为空或超过批改上限（图片10MB）"
        );
        anyhow::ensure!(
            matches!(mime.as_str(), "image/jpeg" | "image/png" | "image/webp"),
            "请使用JPG、PNG或WebP图片"
        );
        let (bytes, mime) = if kind == "arithmetic" {
            (pencil_image::enhance(&bytes)?, "image/png")
        } else {
            (bytes, mime.as_str())
        };
        anyhow::ensure!(bytes.len() <= 10 * 1024 * 1024, "处理后的作业附件过大");
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        data_urls.push(format!("data:{mime};base64,{encoded}"));
    }

    let prompt = if kind == "arithmetic" {
        arithmetic_prompt()
    } else {
        dictation_prompt(&words)
    };
    let content = call_openai_vision(config, &prompt, &data_urls)?;
    let parsed = extract_json(&content).context("模型返回内容不是有效的 JSON，请重试或更换模型")?;
    if kind == "arithmetic" {
        grade_arithmetic(&parsed)
    } else {
        grade_dictation(&words, &parsed)
    }
}

fn call_openai_vision(config: &AiConfig, prompt: &str, data_urls: &[String]) -> Result<String> {
    let mut parts = vec![json!({"type": "text", "text": prompt})];
    for url in data_urls {
        parts.push(json!({
            "type": "image_url",
            "image_url": { "url": url }
        }));
    }
    let body = json!({
        "model": config.model,
        "temperature": 0,
        "messages": [
            {
                "role": "user",
                "content": parts
            }
        ]
    });
    let endpoint = chat_completions_endpoint(&config.url);
    let response = client()?
        .post(&endpoint)
        .bearer_auth(&config.token)
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .map_err(|_| anyhow::anyhow!("模型连接失败或超时，请检查 URL 和网络后重试"))?;
    let status = response.status();
    let mut bytes = Vec::new();
    response
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .context("读取模型响应失败")?;
    anyhow::ensure!(bytes.len() <= 4 * 1024 * 1024, "模型响应过大");
    let value: Value = serde_json::from_slice(&bytes).context("模型返回格式错误")?;
    if !status.is_success() {
        let detail = value["error"]["message"]
            .as_str()
            .or_else(|| value["message"].as_str())
            .or_else(|| value["error"].as_str())
            .unwrap_or("服务返回错误");
        anyhow::bail!("模型调用失败（HTTP {}）：{}", status.as_u16(), detail);
    }
    let message = &value["choices"][0]["message"]["content"];
    let text = if let Some(s) = message.as_str() {
        s.to_owned()
    } else if let Some(arr) = message.as_array() {
        arr.iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        String::new()
    };
    anyhow::ensure!(!text.trim().is_empty(), "模型未返回识别结果");
    Ok(text)
}

fn extract_json(raw: &str) -> Result<Value> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Ok(v);
    }
    if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let body = after
            .strip_prefix("json")
            .or_else(|| after.strip_prefix("JSON"))
            .unwrap_or(after);
        if let Some(end) = body.find("```")
            && let Ok(v) = serde_json::from_str::<Value>(body[..end].trim())
        {
            return Ok(v);
        }
    }
    if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}'))
        && start < end
        && let Ok(v) = serde_json::from_str::<Value>(&trimmed[start..=end])
    {
        return Ok(v);
    }
    anyhow::bail!("无法从模型输出中提取 JSON")
}

fn arithmetic_prompt() -> String {
    r#"你是一个小学数学口算作业图片识别助手。请按从上到下、从左到右的顺序识别图片中每一道口算题，只负责如实识别，不要替学生改正答案。
严格返回 JSON 对象，不要输出其他解释文字，格式如下：
{
  "items": [
    {
      "number": 1,
      "expression": "12 + 8",
      "raw": "20",
      "state": "answered"
    }
  ]
}
字段说明：
- number: 从 1 开始递增的题号。
- expression: 题目算式（不含等号和学生答案，乘号用 *，除号用 /，例如 "35 / 5" 或 "(12 + 8) * 3"）。
- raw: 学生手写的答案原文；未作答填空字符串 ""。
- state: "answered"（已作答且字迹可辨）、"blank"（未作答）、"unclear"（字迹模糊或无法确认）。"#
        .to_owned()
}

fn dictation_prompt(words: &[String]) -> String {
    let list = words
        .iter()
        .enumerate()
        .map(|(i, w)| format!("{}. {}", i + 1, w))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        r#"你是一个英语听写作业图片识别助手。本次听写共有 {} 个词/短语，参考词表顺序如下：
{}

请按顺序如实识别学生在图片中手写的每一个词，不要自动帮学生拼写纠错！如果学生拼错了，请如实写出学生实际写的字母。
严格返回 JSON 对象，不要输出其他解释文字，格式如下：
{{
  "items": [
    {{
      "number": 1,
      "raw": "bus stop",
      "state": "answered"
    }}
  ]
}}
字段说明：
- number: 对应词表序号（1 到 {}）。
- raw: 学生实际手写的内容；未写填空字符串 ""。
- state: "answered"（已作答且可辨认）、"blank"（未作答）、"unclear"（字迹模糊无法确认）。"#,
        words.len(),
        list,
        words.len()
    )
}

fn parse_word_list(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let stripped = line
                .trim_start_matches(|c: char| {
                    c.is_ascii_digit() || matches!(c, '.' | '、' | ')' | '）' | '-' | '*' | ' ')
                })
                .trim();
            if stripped.is_empty() {
                line.to_owned()
            } else {
                stripped.to_owned()
            }
        })
        .collect()
}

fn compute_grade(correct: usize, total: usize, provisional: bool) -> &'static str {
    if total == 0 {
        return "";
    }
    if correct == total && !provisional {
        return "100";
    }
    let ratio = correct as f64 / total as f64;
    if ratio >= 0.85 {
        "优"
    } else if ratio >= 0.70 {
        "良"
    } else if ratio >= 0.50 {
        "中"
    } else {
        "差"
    }
}

fn grade_arithmetic(parsed: &Value) -> Result<Value> {
    let raw_items = parsed["items"].as_array().context("模型未返回题目列表")?;
    anyhow::ensure!(
        !raw_items.is_empty(),
        "未识别到口算题目，请换一张更清晰的图片"
    );
    let mut items = Vec::with_capacity(raw_items.len());
    let mut correct = 0usize;
    let mut incorrect = 0usize;
    let mut pending = 0usize;
    for (idx, item) in raw_items.iter().enumerate() {
        let number = item["number"].as_u64().unwrap_or((idx + 1) as u64);
        let expression = item["expression"].as_str().unwrap_or_default().trim();
        let raw = item["raw"].as_str().unwrap_or_default().trim();
        let state = item["state"].as_str().unwrap_or("answered").trim();
        let (status, hint) = if state == "blank" || raw.is_empty() {
            incorrect += 1;
            ("incorrect", "请补全这道题的答案")
        } else if state == "unclear" || expression.is_empty() {
            pending += 1;
            ("pending", "字迹不清或算式未完全识别，请人工核对")
        } else {
            match (eval_expression(expression), parse_number(raw)) {
                (Some(expected), Some(actual)) if (expected - actual).abs() < 1e-6 => {
                    correct += 1;
                    ("correct", "")
                }
                (Some(_), Some(_)) => {
                    incorrect += 1;
                    ("incorrect", "计算结果有误，请重新计算")
                }
                _ => {
                    pending += 1;
                    ("pending", "算式或答案格式特殊，请人工核对")
                }
            }
        };
        items.push(json!({
            "number": number,
            "expression": expression,
            "raw": raw,
            "state": if raw.is_empty() { "blank" } else { state },
            "status": status,
            "hint": hint,
        }));
    }
    let total = items.len();
    let provisional = pending > 0;
    let grade = compute_grade(correct, total, provisional);
    Ok(json!({
        "input": { "kind": "arithmetic" },
        "report": {
            "grade": grade,
            "provisional": provisional,
            "correct": correct,
            "incorrect": incorrect,
            "pending": pending,
            "total": total,
            "items": items,
        }
    }))
}

fn normalize_word(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn grade_dictation(words: &[String], parsed: &Value) -> Result<Value> {
    let raw_items = parsed["items"]
        .as_array()
        .context("模型未返回听写识别列表")?;
    let mut by_number = std::collections::HashMap::new();
    for (idx, item) in raw_items.iter().enumerate() {
        let number = item["number"].as_u64().unwrap_or((idx + 1) as u64) as usize;
        by_number.insert(number, item);
    }
    let mut items = Vec::with_capacity(words.len());
    let mut correct = 0usize;
    let mut incorrect = 0usize;
    let mut pending = 0usize;
    for (idx, expected) in words.iter().enumerate() {
        let number = idx + 1;
        let item = by_number.get(&number).copied();
        let raw = item
            .and_then(|v| v["raw"].as_str())
            .unwrap_or_default()
            .trim();
        let state = item
            .and_then(|v| v["state"].as_str())
            .unwrap_or(if raw.is_empty() { "blank" } else { "answered" })
            .trim();
        let status = if state == "blank" || raw.is_empty() {
            incorrect += 1;
            "incorrect"
        } else if state == "unclear" {
            pending += 1;
            "pending"
        } else if normalize_word(raw) == normalize_word(expected) {
            correct += 1;
            "correct"
        } else {
            incorrect += 1;
            "incorrect"
        };
        items.push(json!({
            "number": number,
            "raw": raw,
            "state": if raw.is_empty() { "blank" } else { state },
            "status": status,
        }));
    }
    let total = items.len();
    let provisional = pending > 0;
    let grade = compute_grade(correct, total, provisional);
    Ok(json!({
        "input": { "kind": "dictation", "words": words },
        "report": {
            "grade": grade,
            "provisional": provisional,
            "correct": correct,
            "incorrect": incorrect,
            "pending": pending,
            "total": total,
            "items": items,
        }
    }))
}

fn tokenize_english(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '\'' || ch == '’' {
            current.push(if ch == '’' {
                '\''
            } else {
                ch.to_ascii_lowercase()
            });
        } else if !current.is_empty() {
            let trimmed = current.trim_matches('\'');
            if !trimmed.is_empty() {
                words.push(trimmed.to_owned());
            }
            current.clear();
        }
    }
    if !current.is_empty() {
        let trimmed = current.trim_matches('\'');
        if !trimmed.is_empty() {
            words.push(trimmed.to_owned());
        }
    }
    words
}

fn grade_reading(reference: &str, transcript: &str) -> Value {
    let ref_words = tokenize_english(reference);
    let hyp_words = tokenize_english(transcript);
    let n = ref_words.len();
    let m = hyp_words.len();

    // LCS DP to find matched reference words in order.
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if ref_words[i] == hyp_words[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let matched = dp[0][0];
    let mut missed = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n {
        if j < m && ref_words[i] == hyp_words[j] {
            i += 1;
            j += 1;
        } else if j < m && dp[i][j + 1] >= dp[i + 1][j] {
            j += 1;
        } else {
            missed.push(ref_words[i].clone());
            i += 1;
        }
    }

    let accuracy = if n == 0 {
        0.0
    } else {
        matched as f64 / n as f64
    };
    let grade = if n == 0 {
        ""
    } else if accuracy >= 0.95 {
        "100"
    } else if accuracy >= 0.85 {
        "优"
    } else if accuracy >= 0.70 {
        "良"
    } else if accuracy >= 0.50 {
        "中"
    } else {
        "差"
    };
    let mut feedback_lines = vec![
        format!(
            "朗读准确度：{:.0}%（匹配 {}/{} 词）",
            accuracy * 100.0,
            matched,
            n
        ),
        format!("识别内容：{transcript}"),
    ];
    if !missed.is_empty() {
        let mut unique_missed = Vec::new();
        for w in missed {
            if !unique_missed.contains(&w) {
                unique_missed.push(w);
            }
            if unique_missed.len() >= 12 {
                break;
            }
        }
        feedback_lines.push(format!("建议重点练习：{}", unique_missed.join(", ")));
    } else if n > 0 {
        feedback_lines.push("朗读非常完整，继续保持！".to_owned());
    }

    json!({
        "input": { "kind": "reading", "reference": reference },
        "report": {
            "grade": grade,
            "provisional": false,
            "accuracy": accuracy,
            "matched": matched,
            "total": n,
            "transcript": transcript,
            "feedback": feedback_lines.join("\n"),
        }
    })
}

fn parse_number(s: &str) -> Option<f64> {
    s.trim().replace(',', "").parse::<f64>().ok()
}

fn eval_expression(expr: &str) -> Option<f64> {
    let normalized = expr
        .replace(['×', '✕', 'x', 'X'], "*")
        .replace('÷', "/")
        .replace('（', "(")
        .replace('）', ")")
        .replace('－', "-")
        .replace('＋', "+");
    let mut parser = ExprParser::new(&normalized);
    let value = parser.parse_expr()?;
    parser.skip_ws();
    if parser.pos == parser.bytes.len() && value.is_finite() {
        Some(value)
    } else {
        None
    }
}

struct ExprParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> ExprParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }
    fn parse_expr(&mut self) -> Option<f64> {
        let mut left = self.parse_term()?;
        loop {
            self.skip_ws();
            let Some(&op) = self.bytes.get(self.pos) else {
                break;
            };
            if op == b'+' || op == b'-' {
                self.pos += 1;
                let right = self.parse_term()?;
                left = if op == b'+' {
                    left + right
                } else {
                    left - right
                };
            } else {
                break;
            }
        }
        Some(left)
    }
    fn parse_term(&mut self) -> Option<f64> {
        let mut left = self.parse_factor()?;
        loop {
            self.skip_ws();
            let Some(&op) = self.bytes.get(self.pos) else {
                break;
            };
            if op == b'*' || op == b'/' {
                self.pos += 1;
                let right = self.parse_factor()?;
                if op == b'/' {
                    if right.abs() < 1e-12 {
                        return None;
                    }
                    left /= right;
                } else {
                    left *= right;
                }
            } else {
                break;
            }
        }
        Some(left)
    }
    fn parse_factor(&mut self) -> Option<f64> {
        self.skip_ws();
        let &ch = self.bytes.get(self.pos)?;
        if ch == b'(' {
            self.pos += 1;
            let val = self.parse_expr()?;
            self.skip_ws();
            if self.bytes.get(self.pos) == Some(&b')') {
                self.pos += 1;
                Some(val)
            } else {
                None
            }
        } else if ch == b'-' {
            self.pos += 1;
            Some(-self.parse_factor()?)
        } else {
            let start = self.pos;
            let mut has_dot = false;
            while let Some(&b) = self.bytes.get(self.pos) {
                if b.is_ascii_digit() {
                    self.pos += 1;
                } else if b == b'.' && !has_dot {
                    has_dot = true;
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if self.pos == start {
                return None;
            }
            std::str::from_utf8(&self.bytes[start..self.pos])
                .ok()?
                .parse::<f64>()
                .ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_photo(shade: u8) -> Vec<u8> {
        let mut pixels = image::GrayImage::from_pixel(32, 32, image::Luma([220]));
        for y in 4..28 {
            pixels.get_pixel_mut(4 + u32::from(shade) % 24, y)[0] = shade;
        }
        let mut output = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageLuma8(pixels)
            .write_to(&mut output, image::ImageFormat::Png)
            .unwrap();
        output.into_inner()
    }

    #[test]
    fn evaluates_arithmetic_expressions() {
        assert_eq!(eval_expression("12 + 8"), Some(20.0));
        assert_eq!(eval_expression("3 × 4 + 2"), Some(14.0));
        assert_eq!(eval_expression("(10 + 5) ÷ 3"), Some(5.0));
        assert_eq!(eval_expression("10 / 0"), None);
    }

    #[test]
    fn grades_reading_with_lcs_alignment() {
        let perfect = grade_reading("We read together.", "we read together");
        assert_eq!(perfect["report"]["grade"], "100");
        let partial = grade_reading("one two three four five", "one two four five");
        assert_eq!(partial["report"]["grade"], "良");
        assert!(
            partial["report"]["feedback"]
                .as_str()
                .unwrap()
                .contains("three")
        );
    }

    #[test]
    fn calls_openai_compatible_vision_for_arithmetic_and_dictation() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", server.server_addr());
        let worker = std::thread::spawn(move || {
            for expected_kind in ["arithmetic", "dictation"] {
                let mut request = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                assert_eq!(request.url(), "/v1/chat/completions");
                let auth = request
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .unwrap();
                assert_eq!(auth.value.as_str(), "Bearer sk-test");
                let mut body = String::new();
                request.as_reader().read_to_string(&mut body).unwrap();
                let payload: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(payload["model"], "gpt-4o-mini");
                let content = if expected_kind == "arithmetic" {
                    r#"```json
{"items":[{"number":1,"expression":"12 + 8","raw":"20","state":"answered"},{"number":2,"expression":"5 * 6","raw":"31","state":"answered"}]}
```"#
                } else {
                    r#"{"items":[{"number":1,"raw":"bus stop","state":"answered"},{"number":2,"raw":"camra","state":"answered"}]}"#
                };
                let resp = json!({
                    "choices": [{"message": {"content": content}}]
                });
                request
                    .respond(tiny_http::Response::from_string(resp.to_string()))
                    .unwrap();
            }
        });
        let config = AiConfig {
            url: base,
            token: "sk-test".into(),
            model: "gpt-4o-mini".into(),
        };
        let arith = review_vision_with(
            &config,
            &json!({"kind": "arithmetic"}),
            vec![(test_photo(190), "image/png".into())],
        )
        .unwrap();
        assert_eq!(arith["report"]["correct"], 1);
        assert_eq!(arith["report"]["incorrect"], 1);
        assert_eq!(arith["report"]["grade"], "中");

        let dict = review_vision_with(
            &config,
            &json!({"kind": "dictation", "words": "bus stop\ncamera"}),
            vec![(b"fake image".to_vec(), "image/png".into())],
        )
        .unwrap();
        assert_eq!(dict["report"]["correct"], 1);
        assert_eq!(dict["report"]["incorrect"], 1);
        assert_eq!(dict["report"]["items"][1]["status"], "incorrect");
        worker.join().unwrap();
    }
}
