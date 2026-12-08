use anyhow::{Result, bail, ensure};
use futures_util::StreamExt;
use han_agent_runtime::{CancellationToken, RuntimeCommand, RuntimeHandle};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    sync::broadcast::error::RecvError,
};
use tokio_util::codec::{FramedRead, LinesCodec};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: String,
    command: RuntimeCommand,
}

async fn send(output: &mut (impl AsyncWrite + Unpin), value: Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    output.write_all(&bytes).await?;
    output.flush().await?;
    Ok(())
}

/// One private child-process connection; no listener, port, or shared daemon.
pub async fn serve(runtime: &RuntimeHandle, shutdown: &CancellationToken) -> Result<()> {
    let mut input = FramedRead::new(
        tokio::io::stdin(),
        LinesCodec::new_with_max_length(1_000_000),
    );
    let mut output = tokio::io::BufWriter::new(tokio::io::stdout());
    let mut events = runtime.subscribe();
    send(
        &mut output,
        json!({"type":"ready","protocol_version":1,"snapshot":runtime.snapshot()}),
    )
    .await?;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            event = events.recv() => match event {
                Ok(event) => send(&mut output,json!({"type":"event","event":event})).await?,
                Err(RecvError::Lagged(skipped)) => send(&mut output,json!({"type":"snapshot","reason":"lagged","skipped":skipped,"snapshot":runtime.snapshot()})).await?,
                Err(RecvError::Closed) => break,
            },
            line = input.next() => {
                let Some(line) = line else { break; };
                let line = line?;
                let parsed = serde_json::from_str::<Value>(&line);
                let request_id = parsed.as_ref().ok().and_then(|v|v.get("id")).and_then(Value::as_str).map(str::to_owned);
                let request: Result<Request> = (|| {
                    let value = parsed?;
                    let request: Request = serde_json::from_value(value)?;
                    ensure!(!request.id.is_empty() && request.id.len() <= 128,"id 应为 1..=128 字节字符串");
                    Ok(request)
                })();
                match request {
                    Ok(request) => {
                        let stopping = matches!(request.command, RuntimeCommand::Shutdown);
                        let response = runtime.dispatch(request.command).await;
                        match response {
                            Ok(reply) => send(&mut output,json!({"type":"response","id":request.id,"ok":true,"result":reply})).await?,
                            Err(error) => send(&mut output,json!({"type":"response","id":request.id,"ok":false,"error":format!("{error:#}")})).await?,
                        }
                        if stopping { break; }
                    },
                    Err(error) => send(&mut output,json!({"type":"response","id":request_id,"ok":false,"error":format!("{error:#}")})).await?,
                }
            }
        }
    }
    runtime.shutdown().await;
    // Flush terminal events on clean EOF/shutdown, so callers can account for cancellation.
    loop {
        match events.try_recv() {
            Ok(event) => send(&mut output,json!({"type":"event","event":event})).await?,
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(skipped)) => send(&mut output,json!({"type":"snapshot","reason":"lagged","skipped":skipped,"snapshot":runtime.snapshot()})).await?,
            Err(_) => break,
        }
    }
    if shutdown.is_cancelled() {
        bail!(han_agent_runtime::Cancelled);
    }
    Ok(())
}
