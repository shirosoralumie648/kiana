//! Owns one Codex connection. Model calls run in Kiana RPC so we can keep
//! servicing interactive tool requests and interruptions during a turn.
mod history;
mod input;

use std::collections::HashMap;
use std::io;
use std::path::Path;

use futures::{SinkExt, StreamExt, stream::SplitSink};
use kiana_session::AgentSession;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use super::{Launch, Rpc, Socket, events::Events, protocol};

type Writer = SplitSink<Socket, Message>;

pub(super) struct Bridge {
    rpc: Rpc,
    session: AgentSession,
    state: Value,
    models: Vec<Value>,
    opts: Launch,
    home: String,
    thread_id: String,
    events: Events,
    // Late failures of a previous turn must never affect its successor.
    prompt_id: Option<String>,
    pending: HashMap<String, Value>,
    benchmark: bool,
    opened: bool,
}

impl Bridge {
    pub(super) fn new(
        rpc: Rpc,
        state: Value,
        models: Vec<Value>,
        opts: Launch,
        home: &Path,
        session: &AgentSession,
    ) -> Self {
        let thread_id = state["sessionId"]
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok())
            .unwrap_or_else(Uuid::new_v4)
            .to_string();
        let mut events = Events::default();
        events.set_cwd(&opts.cwd);
        Self {
            rpc,
            session: session.clone(),
            state,
            models,
            opts,
            home: home.to_string_lossy().into_owned(),
            thread_id,
            events,
            pending: HashMap::new(),
            prompt_id: None,
            benchmark: false,
            opened: false,
        }
    }

    pub(super) fn benchmark(&self) -> bool {
        self.benchmark
    }

    pub(super) async fn serve(&mut self, socket: Socket) -> io::Result<()> {
        let result = self.connected(socket).await;
        // Also run cleanup when WebSocket decoding or writing fails.
        if self.events.active() {
            self.session.request_abort();
        }
        for id in self.events.pending_ids() {
            let _ = self
                .rpc
                .send(&json!({"type":"extension_ui_response","id":id,"cancelled":true}))
                .await;
        }
        result
    }

    async fn connected(&mut self, socket: Socket) -> io::Result<()> {
        let (mut writer, mut reader) = socket.split();
        loop {
            tokio::select! {
                incoming = reader.next() => {
                    let Some(incoming) = incoming else { break };
                    match incoming.map_err(io::Error::other)? {
                        Message::Text(text) => {
                            let packet: Value = match serde_json::from_str(&text) {
                                Ok(packet) => packet,
                                Err(error) => {
                                    send_error(&mut writer, Value::Null, -32700, &error.to_string()).await?;
                                    continue;
                                }
                            };
                            if self.client(packet, &mut writer).await? { break; }
                        }
                        Message::Ping(bytes) => writer.send(Message::Pong(bytes)).await.map_err(io::Error::other)?,
                        Message::Close(_) => break,
                        _ => {}
                    }
                }
                packet = self.rpc.output.recv() => {
                    let packet = packet.ok_or_else(|| io::Error::other("Kiana RPC session ended"))?;
                    self.receive(packet, &mut writer).await?;
                }
            }
        }
        Ok(())
    }

    async fn client(&mut self, packet: Value, writer: &mut Writer) -> io::Result<bool> {
        let Some(method) = packet["method"].as_str() else {
            if (packet.get("result").is_some() || packet.get("error").is_some())
                && let Some(answer) = self.events.answer(&packet)
            {
                self.rpc.send(&answer).await?;
                send(writer,json!({"method":"serverRequest/resolved","params":{"threadId":self.thread_id,"requestId":packet["id"]}})).await?;
            }
            return Ok(false);
        };
        if method == "exit" {
            return Ok(true);
        }
        let Some(id) = packet.get("id").cloned() else {
            return Ok(false);
        };
        let params = &packet["params"];
        if let Some(thread) = params["threadId"].as_str()
            && thread != self.thread_id
        {
            send_error(
                writer,
                id,
                -32001,
                "This terminal belongs to another Kiana session",
            )
            .await?;
            return Ok(false);
        }
        let result = match method {
            "thread/start" | "thread/resume" | "thread/read" | "thread/list"
            | "thread/turns/list" | "thread/loaded/list" => self.thread(method, params).await,
            "thread/unsubscribe" => Ok(json!({})),
            "thread/name/set" => {
                let name = params["name"].as_str().unwrap_or_default().trim();
                if name.is_empty() || name.len() > 200 {
                    Err("Thread name must contain 1 to 200 characters".into())
                } else {
                    self.session.set_session_name(name);
                    self.state["sessionName"] = json!(name);
                    Ok(json!({}))
                }
            }
            "turn/start" => {
                self.start(id, params, writer).await?;
                return Ok(false);
            }
            "turn/interrupt"
                if self.events.active() && params["turnId"] == self.events.turn_id() =>
            {
                self.session.request_abort();
                Ok(json!({}))
            }
            "turn/interrupt" => Err("No matching active turn".into()),
            "turn/steer"
                if self.events.active() && params["expectedTurnId"] == self.events.turn_id() =>
            {
                match input::prompt(params).await {
                    Ok(mut command) => {
                        let rpc_id = Uuid::new_v4().to_string();
                        command["id"] = json!(rpc_id);
                        command["type"] = json!("steer");
                        self.rpc.send(&command).await?;
                        self.pending.insert(rpc_id, id);
                        return Ok(false);
                    }
                    Err(e) => Err(e),
                }
            }
            "thread/settings/update" => self.settings(params).await.map(|()| json!({})),
            _ => {
                let Some(response) = protocol::startup(
                    method,
                    params,
                    &self.state,
                    &self.models,
                    &self.opts.cwd,
                    &self.home,
                ) else {
                    send_error(
                        writer,
                        id,
                        -32601,
                        &format!("Unsupported Kiana method: {method}"),
                    )
                    .await?;
                    return Ok(false);
                };
                Ok(response)
            }
        };
        match result {
            Ok(result) => send_result(writer, id, result).await?,
            Err(error) => send_error(writer, id, -32602, &error).await?,
        }
        if matches!(method, "thread/start" | "thread/resume") && self.opts.benchmark {
            self.benchmark = true;
        }
        Ok(self.benchmark)
    }

    async fn start(&mut self, id: Value, params: &Value, writer: &mut Writer) -> io::Result<()> {
        if !self.opened || params["threadId"] != self.thread_id || self.events.active() {
            return send_error(writer, id, -32002, "Expected an idle Kiana thread").await;
        }
        let mut command = match input::prompt(params).await {
            Ok(command) => command,
            Err(error) => return send_error(writer, id, -32602, &error).await,
        };
        if let Err(error) = self.configure_model(params).await {
            return send_error(writer, id, -32602, &error).await;
        }
        let turn_id = Uuid::new_v4().to_string();
        let turn = protocol::turn(&turn_id, "inProgress");
        self.events.start(&self.thread_id, &turn_id);
        send_result(writer, id, json!({"turn":turn})).await?;
        send(
            writer,
            json!({"method":"turn/started","params":{"threadId":self.thread_id,"turn":turn}}),
        )
        .await?;
        let text = command["message"].as_str().unwrap_or_default();
        let local = if text.trim() == ":runtime" {
            kiana_session::readonly_commands::execute(&self.session, "/status --runtime")
        } else if self.opts.work
            && let Some(args) = input::work_command(text)
        {
            Some(kiana_session::panel_commands::execute_work(&self.session, args).await)
        } else {
            None
        };
        // Local commands above remain available before the first model is configured.
        let local = local.or_else(|| {
            kiana_session::readonly_commands::selected_model_id(&self.session)
                .is_none()
                .then(|| Err(kiana_server::print_mode::NO_MODELS_HELP.to_owned()))
        });
        if let Some(result) = local {
            for packet in self.events.local_result(result) {
                send(writer, packet).await?;
            }
            return Ok(());
        }
        if let Some(images) = command["images"].as_array_mut() {
            images.extend(self.opts.images.drain(..).map(|image| json!(image)));
        }
        let request = Uuid::new_v4().to_string();
        command["id"] = json!(request);
        self.prompt_id = Some(request);
        self.rpc.send(&command).await
    }

    async fn receive(&mut self, packet: Value, writer: &mut Writer) -> io::Result<()> {
        if packet["type"] == "response" {
            let Some(key) = packet["id"].as_str() else {
                return Ok(());
            };
            if let Some(id) = self.pending.remove(key) {
                if packet["success"] == true {
                    return send_result(writer, id, json!({"turnId":self.events.turn_id()})).await;
                }
                return send_error(
                    writer,
                    id,
                    -32000,
                    packet["error"].as_str().unwrap_or("Steering failed"),
                )
                .await;
            }
            if self.prompt_id.as_deref() != Some(key) {
                return Ok(());
            }
            self.prompt_id = None;
        }
        for event in self.events.event(&packet) {
            if event["type"] == "extension_ui_response" {
                self.rpc.send(&event).await?;
            } else {
                send(writer, event).await?;
            }
        }
        Ok(())
    }
}

async fn send(writer: &mut Writer, packet: Value) -> io::Result<()> {
    writer
        .send(Message::Text(kiana_json::stringify_native(&packet).into()))
        .await
        .map_err(io::Error::other)
}

async fn send_result(writer: &mut Writer, id: Value, result: Value) -> io::Result<()> {
    send(writer, json!({"id":id,"result":result})).await
}

async fn send_error(writer: &mut Writer, id: Value, code: i32, message: &str) -> io::Result<()> {
    send(
        writer,
        json!({"id":id,"error":{"code":code,"message":message}}),
    )
    .await
}
