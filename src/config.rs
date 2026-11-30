use reqwest::Url;

/// Hosts a los que el cliente puede conectarse (HTTP y WebSocket). Por ahora, solo el servidor local.
pub const ALLOWED_HOSTS: &[&str] = &["localhost", "127.0.0.1", "[::1]"];

const DEFAULT_SERVER_URL: &str = "http://localhost:8080";

/// URL base del servidor: SERVER_URL del .env, o localhost:8080 si no está.
pub fn server_url() -> Result<Url, String> {
    dotenvy::dotenv().ok();
    check(&std::env::var("SERVER_URL").unwrap_or_else(|_| DEFAULT_SERVER_URL.into()))
}

/// Valida que `raw` sea http(s) y apunte a un host de ALLOWED_HOSTS.
pub fn check(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|e| format!("SERVER_URL inválida: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("SERVER_URL debe ser http o https: {raw}"));
    }
    let host = url.host_str().unwrap_or_default();
    if !ALLOWED_HOSTS.contains(&host) {
        return Err(format!("Host no permitido: {host}"));
    }
    Ok(url)
}

/// Endpoint `path` del servidor, p. ej. "auth/login".
pub fn endpoint(path: &str) -> Result<Url, String> {
    server_url()?.join(path).map_err(|e| e.to_string())
}

/// WebSocket del chat: el mismo host con ws/wss en /ws.
pub fn ws_url() -> Result<Url, String> {
    let mut url = endpoint("ws")?;
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme).map_err(|_| "No se pudo armar la URL del WebSocket.")?;
    Ok(url)
}
