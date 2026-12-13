//! Image input (docs/image-input/04-engineering/technical-design.md).
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{Agent, RuntimeCommand, RuntimeEvent, RuntimeHandle, RuntimeReply};
use mako_sdk::{
    Completion, ImageRef, Message, ModelProvider, Permissions, WorkspaceTools,
    provider::wire_messages,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";

type Requests = Arc<Mutex<Vec<(Vec<Message>, Vec<Value>)>>>;

struct Scripted {
    vision: bool,
    replies: Mutex<VecDeque<Value>>,
    requests: Requests,
}

#[async_trait]
impl ModelProvider for Scripted {
    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
        self.requests
            .lock()
            .unwrap()
            .push((messages.to_vec(), tools.to_vec()));
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(json!({"role":"assistant","content":"done"}));
        Ok(Completion {
            message: serde_json::from_value(reply)?,
            usage: Value::Null,
        })
    }
    fn supports_images(&self) -> bool {
        self.vision
    }
}

fn make(dir: &std::path::Path, vision: bool, replies: Vec<Value>) -> (Agent, Requests) {
    let requests = Requests::default();
    let model = Scripted {
        vision,
        replies: Mutex::new(replies.into()),
        requests: requests.clone(),
    };
    let tools = WorkspaceTools::new(dir, Permissions::default()).unwrap();
    (
        Agent::new(Box::new(model), tools, "qwen", "qwen4-max", 8, 1 << 24),
        requests,
    )
}

fn tool_names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn attached_images_are_sent_saved_and_restored() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join(".mako/sessions/a.session.json");
    let (mut agent, requests) = make(dir.path(), true, vec![]);
    agent.set_session(&session, false).unwrap();
    let image = ImageRef::from_bytes("shot.png", PNG.to_vec()).unwrap();
    agent.attach_images(vec![image.clone()]).unwrap();
    agent.run("这个报错是什么意思").await.unwrap();

    let (messages, _) = requests.lock().unwrap()[0].clone();
    let user = messages.last().unwrap();
    assert_eq!(user.content.as_deref(), Some("这个报错是什么意思"));
    assert_eq!(user.images.len(), 1);
    let stored = dir
        .path()
        .join(".mako/images")
        .join(format!("{}.png", image.sha256));
    assert_eq!(std::fs::read(&stored).unwrap(), PNG);
    // The session file holds a reference, not the bytes.
    let text = std::fs::read_to_string(&session).unwrap();
    assert!(text.contains("mako_images") && !text.contains("base64"));

    // A resumed session still sends the image.
    let (mut resumed, requests) = make(dir.path(), true, vec![]);
    resumed.set_session(&session, true).unwrap();
    resumed.run("再看一次").await.unwrap();
    let (messages, _) = requests.lock().unwrap()[0].clone();
    let wire = wire_messages(&messages, true);
    let first_user = wire.iter().find(|m| m["role"] == "user").unwrap();
    assert_eq!(first_user["content"][1]["type"], "image_url");

    // Images are attached to one message only.
    let user_messages: Vec<_> = messages.iter().filter(|m| m.role == "user").collect();
    assert!(user_messages[1].images.is_empty());
}

#[tokio::test]
async fn non_vision_models_refuse_attachments_and_hide_view_image() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, requests) = make(dir.path(), false, vec![]);
    let image = ImageRef::from_bytes("shot.png", PNG.to_vec()).unwrap();
    let error = agent.attach_images(vec![image]).unwrap_err().to_string();
    assert!(
        error.contains("不支持图片输入") && error.contains("vision_models"),
        "{error}"
    );
    agent.run("hi").await.unwrap();
    let (_, tools) = requests.lock().unwrap()[0].clone();
    assert!(!tool_names(&tools).contains(&"view_image".to_owned()));
}

#[tokio::test]
async fn view_image_adds_the_image_as_a_following_user_message() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("docs")).unwrap();
    std::fs::write(dir.path().join("docs/ui.png"), PNG).unwrap();
    let call = json!({"role":"assistant","content":null,"tool_calls":[
        {"id":"c1","type":"function","function":{"name":"view_image","arguments":"{\"path\":\"docs/ui.png\"}"}},
        {"id":"c2","type":"function","function":{"name":"view_image","arguments":"{\"path\":\"../etc.png\"}"}}
    ]});
    let (mut agent, requests) = make(dir.path(), true, vec![call]);
    let result = agent.run("看看设计稿").await.unwrap();
    assert_eq!(result.text, "done");
    let requests = requests.lock().unwrap();
    assert!(tool_names(&requests[0].1).contains(&"view_image".to_owned()));
    let messages = &requests[1].0;
    let n = messages.len();
    assert_eq!(messages[n - 3].role, "tool");
    assert!(
        messages[n - 3]
            .content
            .as_deref()
            .unwrap()
            .contains("已加载图片 docs/ui.png")
    );
    assert_eq!(messages[n - 2].role, "tool");
    assert!(
        messages[n - 2]
            .content
            .as_deref()
            .unwrap()
            .contains("\"ok\":false")
    );
    let user = &messages[n - 1];
    assert_eq!(user.role, "user");
    assert_eq!(user.images.len(), 1);
    assert_eq!(user.images[0].name, "docs/ui.png");
    assert!(user.content.as_deref().unwrap().starts_with("[view_image]"));
    agent.session.validate().unwrap();
}

#[tokio::test]
async fn images_count_toward_the_context_estimate() {
    let dir = tempfile::tempdir().unwrap();
    let (mut plain, _) = make(dir.path(), true, vec![]);
    plain.run("x").await.unwrap();
    let (mut with_image, _) = make(dir.path(), true, vec![]);
    with_image
        .attach_images(vec![ImageRef::from_bytes("a.png", PNG.to_vec()).unwrap()])
        .unwrap();
    with_image.run("x").await.unwrap();
    let a = plain.context_usage().unwrap();
    let b = with_image.context_usage().unwrap();
    assert!(b.estimated_tokens >= a.estimated_tokens + mako_sdk::image::IMAGE_TOKEN_ESTIMATE);
    assert!(b.user_tokens >= a.user_tokens + mako_sdk::image::IMAGE_TOKEN_ESTIMATE);
}

#[tokio::test]
async fn protocol_submit_accepts_image_paths() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.png"), PNG).unwrap();
    let (agent, requests) = make(dir.path(), true, vec![]);
    let runtime = RuntimeHandle::new(agent);
    assert!(runtime.snapshot().supports_images);
    let mut events = runtime.subscribe();
    let command: RuntimeCommand =
        serde_json::from_value(json!({"type":"submit","prompt":"看图","images":["a.png"]}))
            .unwrap();
    assert!(matches!(
        runtime.dispatch(command).await.unwrap(),
        RuntimeReply::Started { .. }
    ));
    let mut shown = None;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap();
        match event.event {
            RuntimeEvent::Started { prompt } => shown = Some(prompt),
            RuntimeEvent::Completed { .. } => break,
            RuntimeEvent::Failed { error } => panic!("{error}"),
            _ => {}
        }
    }
    assert!(shown.unwrap().contains("[图片] a.png"));
    let (messages, _) = requests.lock().unwrap()[0].clone();
    assert_eq!(messages.last().unwrap().images.len(), 1);
    let history = runtime.transcript().unwrap();
    assert!(history[0].content.contains("[图片] a.png"));

    // Plain submits without images stay valid for older clients.
    let command: RuntimeCommand =
        serde_json::from_value(json!({"type":"submit","prompt":"hi"})).unwrap();
    assert!(
        serde_json::to_value(&command)
            .unwrap()
            .get("images")
            .is_none()
    );
    // A missing file fails before the run starts.
    let command: RuntimeCommand =
        serde_json::from_value(json!({"type":"submit","prompt":"x","images":["nope.png"]}))
            .unwrap();
    assert!(runtime.dispatch(command).await.is_err());
}

#[tokio::test]
async fn refused_attachments_never_reach_a_later_message() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, requests) = make(dir.path(), false, vec![]);
    let runtime = RuntimeHandle::new(agent);
    assert!(!runtime.snapshot().supports_images);
    let image = ImageRef::from_bytes("a.png", PNG.to_vec()).unwrap();
    assert!(runtime.submit_with_images("x", vec![image]).is_err());
    let mut events = runtime.subscribe();
    runtime.submit("hi").unwrap();
    while !matches!(
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap()
            .event,
        RuntimeEvent::Completed { .. }
    ) {}
    let (messages, _) = requests.lock().unwrap()[0].clone();
    assert!(messages.iter().all(|m| m.images.is_empty()));
}
