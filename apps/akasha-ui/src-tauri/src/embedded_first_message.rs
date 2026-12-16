use serde_json::Value;

pub(crate) fn verified_reply(ok: bool, result: &Value) -> Result<&str, &'static str> {
    if !ok {
        return Err(match result["error"].as_str() {
            Some("embedded_busy") => "embedded_busy",
            Some("embedded_timeout") => "embedded_timeout",
            Some("embedded_unavailable") => "embedded_unavailable",
            Some("embedded_backend_unmeasured") => "embedded_backend_unmeasured",
            _ => "embedded_unverified",
        });
    }
    if result["ok"].as_bool() != Some(true)
        || result["provider"].as_str() != Some("akasha_embedded")
        || result["model"].as_str() != Some("default")
        || result["fallback"].as_bool() != Some(false)
        || !matches!(
            result["backend"].as_str(),
            Some("candle" | "llama_cpp")
        )
        || !result["prompt_tokens"]
            .as_u64()
            .is_some_and(|tokens| tokens > 0)
        || !result["completion_tokens"]
            .as_u64()
            .is_some_and(|tokens| tokens > 0)
    {
        return Err("embedded_unverified");
    }
    result["reply"]
        .as_str()
        .filter(|reply| !reply.trim().is_empty() && reply.len() <= 4096)
        .ok_or("embedded_unverified")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid() -> Value {
        json!({
            "ok":true, "provider":"akasha_embedded", "model":"default",
            "backend":"candle", "fallback":false,
            "prompt_tokens":12, "completion_tokens":3, "reply":"Bonjour !"
        })
    }

    #[test]
    fn accepts_the_actual_validated_reply_without_rewriting_it() {
        assert_eq!(verified_reply(true, &valid()), Ok("Bonjour !"));
    }

    #[test]
    fn false_success_and_incomplete_evidence_are_rejected() {
        for old in [
            json!({"ok":true, "reply":"OK"}),
            json!({"status":"done"}),
            json!({}),
        ] {
            assert_eq!(verified_reply(true, &old), Err("embedded_unverified"));
        }
        for (key, value) in [
            ("reply", json!(" ")),
            ("model", json!("other")),
            ("provider", json!("ollama")),
            ("backend", json!("cuda")),
            ("backend", json!("baguettotron")),
            ("fallback", json!(true)),
            ("fallback", Value::Null),
            ("prompt_tokens", json!(0)),
            ("completion_tokens", json!(-1)),
            ("completion_tokens", json!("3")),
        ] {
            let mut result = valid();
            result[key] = value;
            assert_eq!(verified_reply(true, &result), Err("embedded_unverified"));
        }
        assert_eq!(verified_reply(false, &valid()), Err("embedded_unverified"));
    }

    #[test]
    fn cold_model_timeout_and_busy_are_not_successes() {
        let codes = ["embedded_busy", "embedded_timeout", "embedded_unavailable", "embedded_backend_unmeasured"];
        for code in codes {
            assert_eq!(verified_reply(false, &json!({"error":code})), Err(code));
        }
    }
}
