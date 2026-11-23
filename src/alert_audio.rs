use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::env;
use tokio_tungstenite::{connect_async, tungstenite::Message};
use url::Url;

/// Opens a short Gemini Live session and returns streamed PCM response audio.
pub async fn generate_spoken_alert(
    text: &str,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let key = env::var("GEMINI_API_KEY")?;
    let model = env::var("GEMINI_LIVE_MODEL")
        .unwrap_or_else(|_| "gemini-3.1-flash-live-preview".to_owned());
    let mut endpoint = Url::parse("wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent")?;
    endpoint.query_pairs_mut().append_pair("key", &key);
    let (socket, _) = connect_async(endpoint.as_str()).await?;
    let (mut tx, mut rx) = socket.split();
    let setup = json!({"setup":{"model":format!("models/{model}"),"generationConfig":{"responseModalities":["AUDIO"]},"systemInstruction":{"parts":[{"text":"Speak one concise motorcycle safety alert. Do not add commentary."}]}}});
    tx.send(Message::Text(setup.to_string().into())).await?;
    let client_content = json!({"clientContent":{"turns":[{"role":"user","parts":[{"text":text}]}],"turnComplete":true}});
    tx.send(Message::Text(client_content.to_string().into()))
        .await?;
    let mut audio = Vec::new();
    while let Some(message) = rx.next().await {
        let Message::Text(text) = message? else {
            continue;
        };
        let value: serde_json::Value = serde_json::from_str(&text)?;
        collect_inline_audio(&value, &mut audio);
        if value.get("setupComplete").is_some() && !audio.is_empty() {
            break;
        }
        if value
            .get("serverContent")
            .and_then(|v| v.get("turnComplete"))
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            break;
        }
    }
    let _ = tx.send(Message::Close(None)).await;
    if audio.is_empty() {
        return Err("Gemini returned no audio".into());
    }
    Ok(audio)
}

fn collect_inline_audio(value: &serde_json::Value, output: &mut Vec<u8>) {
    if let Some(data) = value
        .get("inlineData")
        .and_then(|v| v.get("data"))
        .and_then(|v| v.as_str())
    {
        if let Ok(bytes) = BASE64.decode(data) {
            output.extend(bytes);
        }
    }
    if let Some(object) = value.as_object() {
        for child in object.values() {
            collect_inline_audio(child, output);
        }
    }
    if let Some(array) = value.as_array() {
        for child in array {
            collect_inline_audio(child, output);
        }
    }
}
