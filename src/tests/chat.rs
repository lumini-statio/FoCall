use crate::auth::Tokens;
use crate::chat::{Event, outgoing, parse};

#[test]
fn parse_works() {
    let m = r#"{"user":"ana","group":{"id":"g1","name":"amigos"},"text":"hola","sentAt":"2026-11-29T10:00:00Z"}"#;
    assert_eq!(parse(m), Some(Event::Message { user: "ana".into(), group_id: "g1".into(), group_name: "amigos".into(), text: "hola".into(), sent_at: Some("2026-11-29T10:00:00Z".into()) }));
    assert_eq!(parse(r#"{"refresh":true}"#), Some(Event::Refresh));
    assert_eq!(parse(r#"{"token":"a","refreshToken":"r"}"#), Some(Event::Tokens(Tokens { access: "a".into(), refresh: "r".into() })));
    assert_eq!(parse(r#"{"error":"JSON inválido"}"#), Some(Event::Error("JSON inválido".into())));
    assert_eq!(parse(r#"{"user":"ana","text":"sin grupo"}"#), None);
    assert_eq!(parse(r#"{"addedToGroup":{"id":"g2","name":"trabajo"}}"#), Some(Event::AddedToGroup { id: "g2".into(), name: "trabajo".into() }));
    assert_eq!(parse(r#"{"addedToGroup":{"id":"g2"}}"#), None);
    assert_eq!(parse("no es json"), None);
}

#[test]
fn outgoing_works() {
    assert_eq!(outgoing("ana", "g1", "hola"), serde_json::json!({ "nickname": "ana", "groupId": "g1", "text": "hola" }));
}

/// Servidor local: corta la 1.ª conexión de golpe (el cliente reconecta) y cierra la 2.ª con POLICY_VIOLATION, como al hacer logout (no reconecta).
#[test]
fn run_reconecta_salvo_que_se_cierre_la_sesion() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::{
        protocol::{CloseFrame, frame::coding::CloseCode},
    };

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut seen = vec![];
            for i in 0..2 {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                seen.push(ws.next().await.unwrap().unwrap().into_text().unwrap().to_string());
                if i == 1 {
                    ws.close(Some(CloseFrame { code: CloseCode::Policy, reason: "".into() })).await.unwrap();
                    while ws.next().await.is_some() {}
                }
            }
            seen
        });
        let (_tx, out) = tokio::sync::mpsc::unbounded_channel();
        let (events, _) = tokio::sync::mpsc::unbounded_channel();
        let tokens = Tokens { access: "a".into(), refresh: "r".into() };
        let reason = crate::chat::run(url, tokens, out, events).await;
        assert!(reason.contains("servidor"), "{reason}");
        assert_eq!(server.await.unwrap(), [r#"{"token":"a"}"#; 2], "cada conexión se autentica");
    });
}
