use reqwest::{Method, StatusCode, redirect::Policy};
use serde_json::{Value, json};

use crate::config;

/// Tokens del servidor (/auth/login). Se guardan en el keyring.
#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    pub access: String,
    pub refresh: String,
}

/// Sesión iniciada: el nickname sale de /auth/me (el de public.users, el que exige el chat).
pub struct Session {
    pub nickname: String,
    pub tokens: Tokens,
}

/// Lee los tokens de la respuesta de /auth/login o /auth/register; None si no vinieron (p. ej. falta confirmar el email).
pub fn parse_tokens(v: &Value) -> Option<Tokens> {
    Some(Tokens { access: v["access_token"].as_str()?.to_owned(), refresh: v["refresh_token"].as_str()?.to_owned() })
}

async fn send(method: Method, path: &str, token: Option<&str>, body: Option<Value>) -> Result<(StatusCode, Value), String> {
    // Sin redirecciones: podrían llevar a un host fuera de ALLOWED_HOSTS.
    let client = reqwest::Client::builder().redirect(Policy::none()).build().map_err(|e| e.to_string())?;
    let mut req = client.request(method, config::endpoint(path)?);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    if let Some(b) = body {
        req = req.json(&b);
    }
    let res = req.send().await.map_err(|e| format!("Sin conexión con el servidor: {e}"))?;
    let status = res.status();
    Ok((status, res.json().await.unwrap_or_default()))
}

/// Mensaje para una respuesta fallida: el {"error"} del servidor o, si no vino, uno genérico sin detalles internos.
/// (Un 401 sin cuerpo puede ser la api key o una excepción no manejada, que Spring redirige a /error.)
pub fn error(status: StatusCode, v: &Value) -> String {
    match v["error"].as_str() {
        Some(e) => e.to_owned(),
        None => {
            eprintln!("Respuesta fallida sin detalle: {status}");
            "Hubo un error, comunicarse con un administrador.".into()
        }
    }
}

/// Request autenticada con el access token; devuelve el cuerpo si salió bien. `body` Null no manda cuerpo.
pub async fn call(method: Method, path: &str, tokens: &Tokens, body: Value) -> Result<Value, String> {
    let (status, v) = send(method, path, Some(&tokens.access), Some(body).filter(|b| !b.is_null())).await?;
    match status {
        s if s.is_success() => Ok(v),
        StatusCode::UNAUTHORIZED => Err("Tu sesión venció. Iniciá sesión de nuevo.".into()),
        s => Err(error(s, &v)),
    }
}

/// Pide /auth/me con `tokens`. None si el servidor rechaza el token (401/403): la sesión venció.
async fn me(tokens: Tokens) -> Result<Option<Session>, String> {
    let (status, v) = send(Method::GET, "auth/me", Some(&tokens.access), None).await?;
    if matches!(status.as_u16(), 401 | 403) {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(error(status, &v));
    }
    let nickname = v["nickname"].as_str().ok_or("Respuesta del servidor sin nickname.")?.to_owned();
    Ok(Some(Session { nickname, tokens }))
}

/// POST a `path`; si la respuesta trae tokens, completa la sesión con /auth/me.
async fn sign(path: &str, body: Value) -> Result<Option<Session>, String> {
    let (status, v) = send(Method::POST, path, None, Some(body)).await?;
    if !status.is_success() {
        return Err(error(status, &v));
    }
    let Some(tokens) = parse_tokens(&v) else { return Ok(None) };
    me(tokens).await?.map(Some).ok_or_else(|| "El servidor rechazó el token recién emitido.".into())
}

pub async fn login(email: &str, password: &str) -> Result<Session, String> {
    sign("auth/login", json!({ "email": email, "password": password })).await?.ok_or_else(|| "Respuesta del servidor sin token.".into())
}

pub async fn register(nickname: &str, name: Option<&str>, email: &str, password: &str) -> Result<Option<Session>, String> {
    sign("auth/register", json!({ "email": email, "password": password, "nickname": nickname, "name": name })).await
}

/// Canjea el refresh token por tokens nuevos. None si el servidor lo rechaza (vencido o ya usado): hay que loguearse.
async fn refresh(refresh_token: &str) -> Result<Option<Tokens>, String> {
    let (status, v) = send(Method::POST, "auth/refresh", None, Some(json!({ "refreshToken": refresh_token }))).await?;
    if matches!(status.as_u16(), 400 | 401 | 403 | 404) {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(error(status, &v));
    }
    parse_tokens(&v).map(Some).ok_or_else(|| "Respuesta del servidor sin token.".into())
}

/// Restaura una sesión guardada: si el access token venció, lo renueva con el refresh token. None si venció también el refresh token.
pub async fn restore(tokens: Tokens) -> Result<Option<Session>, String> {
    if let Some(s) = me(tokens.clone()).await? {
        return Ok(Some(s));
    }
    let Some(fresh) = refresh(&tokens.refresh).await? else { return Ok(None) };
    me(fresh).await
}

// Una entrada por cuenta, indexada por nickname (único).
fn entry(nickname: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new("jaw-jo", nickname).map_err(|e| format!("Keyring: {e}"))
}

pub fn save_tokens(nickname: &str, t: &Tokens) -> Result<(), String> {
    let v = json!({ "access_token": t.access, "refresh_token": t.refresh });
    entry(nickname)?.set_password(&v.to_string()).map_err(|e| format!("Keyring: {e}"))
}

/// None si no hay tokens o tienen el formato viejo (solo el refresh token de Supabase).
pub fn load_tokens(nickname: &str) -> Option<Tokens> {
    parse_tokens(&serde_json::from_str(&entry(nickname).ok()?.get_password().ok()?).ok()?)
}

pub fn delete_token(nickname: &str) {
    let _ = entry(nickname).map(|e| e.delete_credential());
}
