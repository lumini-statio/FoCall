use std::collections::VecDeque;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage, protocol::frame::coding::CloseCode};

use crate::auth::Tokens;

/// Lo que llega del WebSocket del chat.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// `sent_at`: fecha de envío según el servidor (ISO 8601, p. ej. "2026-11-29T10:00:00Z"); None si no vino.
    Message { user: String, group_id: String, group_name: String, text: String, sent_at: Option<String> },
    /// Al usuario lo agregaron a un grupo.
    AddedToGroup { id: String, name: String },
    /// Pide renovar el token: se responde con el refresh token.
    Refresh,
    /// Tokens renovados.
    Tokens(Tokens),
    Error(String),
}

/// Interpreta un mensaje del servidor; None si no es ninguno de los conocidos.
pub fn parse(text: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v["refresh"] == true {
        return Some(Event::Refresh);
    }
    if let Some(e) = v["error"].as_str() {
        return Some(Event::Error(e.to_owned()));
    }
    if let (Some(access), Some(refresh)) = (v["token"].as_str(), v["refreshToken"].as_str()) {
        return Some(Event::Tokens(Tokens { access: access.into(), refresh: refresh.into() }));
    }
    let s = |x: &Value| x.as_str().map(str::to_owned);
    if let Some(g) = v.get("addedToGroup") {
        return Some(Event::AddedToGroup { id: s(&g["id"])?, name: s(&g["name"])? });
    }
    Some(Event::Message { user: s(&v["user"])?, group_id: s(&v["group"]["id"])?, group_name: s(&v["group"]["name"])?, text: s(&v["text"])?, sent_at: s(&v["sentAt"]) })
}

/// Mensaje a enviar a un grupo.
pub fn outgoing(nickname: &str, group_id: &str, text: &str) -> Value {
    json!({ "nickname": nickname, "groupId": group_id, "text": text })
}

const MIN_RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(30);

/// Cómo terminó una conexión.
enum End {
    /// No tiene sentido reintentar (sesión cerrada en la app o en el servidor, conexión rechazada).
    Stop(String),
    Retry(String),
}

/// Conecta a `url`, se autentica con `tokens` y reenvía lo de `out` al servidor; los eventos (menos Refresh, que responde solo) van a `events`.
/// Si la conexión se corta, reconecta con espera creciente (1 s a 30 s). Termina, devolviendo el motivo, cuando se suelta el emisor de `out`
/// o el servidor cierra la sesión (logout, token vencido u otra conexión del mismo usuario).
pub async fn run(url: String, mut tokens: Tokens, mut out: UnboundedReceiver<Value>, events: UnboundedSender<Event>) -> String {
    // Mensajes ya sacados de `out` que todavía no se mandaron: sobreviven a las reconexiones.
    let mut queue = VecDeque::new();
    let mut delay = MIN_RETRY;
    loop {
        match connect(&url, &mut tokens, &mut out, &events, &mut queue, &mut delay).await {
            End::Stop(reason) => return reason,
            End::Retry(reason) => eprintln!("{reason} Reintentando en {} s.", delay.as_secs()),
        }
        tokio::time::sleep(delay).await;
        if out.is_closed() {
            return "Sesión cerrada.".into();
        }
        delay = (delay * 2).min(MAX_RETRY);
    }
}

async fn connect(
    url: &str,
    tokens: &mut Tokens,
    out: &mut UnboundedReceiver<Value>,
    events: &UnboundedSender<Event>,
    queue: &mut VecDeque<Value>,
    delay: &mut Duration,
) -> End {
    let mut ws = match tokio_tungstenite::connect_async(url).await {
        Ok((ws, _)) => ws,
        // 4xx en el handshake: reintentar no cambia nada.
        Err(WsError::Http(res)) if res.status().is_client_error() => return End::Stop(format!("El servidor rechazó la conexión del chat ({}).", res.status())),
        Err(e) => return End::Retry(format!("Sin conexión con el chat: {e}.")),
    };
    *delay = MIN_RETRY;
    let lost = |e: WsError| End::Retry(format!("Se cortó la conexión con el chat: {e}."));
    if let Err(e) = ws.send(WsMessage::text(json!({ "token": tokens.access }).to_string())).await {
        return lost(e);
    }
    loop {
        while let Some(v) = queue.front() {
            if let Err(e) = ws.send(WsMessage::text(v.to_string())).await {
                return lost(e);
            }
            queue.pop_front();
        }
        tokio::select! {
            v = out.recv() => match v {
                Some(v) => queue.push_back(v),
                None => {
                    let _ = ws.close(None).await;
                    return End::Stop("Sesión cerrada.".into());
                }
            },
            msg = ws.next() => match msg {
                Some(Ok(WsMessage::Text(t))) => match parse(&t) {
                    Some(Event::Refresh) => queue.push_front(json!({ "refreshToken": tokens.refresh })),
                    Some(ev) => {
                        if let Event::Tokens(t) = &ev {
                            *tokens = t.clone();
                        }
                        let _ = events.send(ev);
                    }
                    None => eprintln!("Mensaje desconocido del servidor: {t}"),
                },
                // El servidor cierra con POLICY_VIOLATION al hacer logout, si el token venció o si otra conexión lo reemplazó.
                Some(Ok(WsMessage::Close(Some(f)))) if f.code == CloseCode::Policy => return End::Stop("La sesión del chat se cerró en el servidor.".into()),
                // 1011 (SERVER_ERROR) es una excepción no manejada en el handler del servidor.
                Some(Ok(WsMessage::Close(Some(f)))) => return End::Retry(format!("El servidor cerró la conexión del chat (código {}, {:?}).", u16::from(f.code), f.reason.as_str())),
                Some(Ok(WsMessage::Close(None))) | None => return End::Retry("El servidor cerró la conexión del chat.".into()),
                Some(Ok(_)) => {}
                Some(Err(e)) => return lost(e),
            },
        }
    }
}
