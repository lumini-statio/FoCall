use crate::auth::{Tokens, parse_tokens};

#[test]
fn parse_tokens_works() {
    let v = serde_json::json!({ "access_token": "a", "refresh_token": "r", "user": { "id": "x" } });
    assert_eq!(parse_tokens(&v), Some(Tokens { access: "a".into(), refresh: "r".into() }));
    // Registro con confirmación de email: viene el usuario sin tokens.
    assert_eq!(parse_tokens(&serde_json::json!({ "id": "x" })), None);
    // Formato viejo del keyring: solo el refresh token como texto.
    assert_eq!(parse_tokens(&serde_json::json!("r")), None);
}

#[test]
fn error_no_confunde_un_401_con_sesion_vencida() {
    use crate::auth::error;
    use reqwest::StatusCode;
    assert_eq!(error(StatusCode::UNAUTHORIZED, &serde_json::Value::Null), "Hubo un error, comunicarse con un administrador.");
    assert_eq!(error(StatusCode::UNAUTHORIZED, &serde_json::json!({ "error": "Credenciales inválidas" })), "Credenciales inválidas");
    assert_eq!(error(StatusCode::BAD_GATEWAY, &serde_json::Value::Null), "Hubo un error, comunicarse con un administrador.");
}
