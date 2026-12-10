use reqwest::Method;
use serde_json::{Value, json};

use crate::auth::{self, Tokens};

/// Crea el grupo `name`; quien lo crea (el del token) queda adentro. Devuelve el id del grupo.
pub async fn create(tokens: &Tokens, name: &str) -> Result<String, String> {
    let v = auth::call(Method::POST, "groups", tokens, json!({ "name": name })).await?;
    v["id"].as_str().map(str::to_owned).ok_or_else(|| "Respuesta del servidor sin id de grupo.".into())
}

/// Invita a `nickname` al grupo. El servidor exige que quien invita (el del token) pertenezca al grupo.
pub async fn invite(tokens: &Tokens, nickname: &str, group_id: &str) -> Result<(), String> {
    auth::call(Method::POST, "groups/users", tokens, json!({ "nickname": nickname, "groupId": group_id })).await.map(|_| ())
}

/// Grupos de `nickname` en el servidor como (nombre, id). El servidor exige que sea el del token.
pub async fn of_user(tokens: &Tokens, nickname: &str) -> Result<Vec<(String, String)>, String> {
    // shortcut: el nickname va sin escapar en la ruta; si el servidor permite '/', '?' o '#' en nicknames, escaparlo.
    let v = auth::call(Method::GET, &format!("groups/users/{nickname}"), tokens, Value::Null).await?;
    let list = v.as_array().ok_or("Respuesta del servidor sin lista de grupos.")?;
    Ok(list.iter().filter_map(|g| Some((g["name"].as_str()?.to_owned(), g["id"].as_str()?.to_owned()))).collect())
}

/// Miembros por página en la configuración del grupo.
pub const PAGE: usize = 10;

/// Datos del grupo tal como los manda el servidor.
pub async fn data(tokens: &Tokens, group_id: &str) -> Result<Value, String> {
    auth::call(Method::GET, &format!("groups/{group_id}/data"), tokens, Value::Null).await
}

/// Integrante del grupo: (id, nickname, admin); id vacío si el servidor no lo manda.
pub type Member = (String, String, bool);

/// Página `page` (desde 0) de integrantes del grupo, ordenados por nickname, y si hay más.
pub async fn members(tokens: &Tokens, group_id: &str, page: usize) -> Result<(Vec<Member>, bool), String> {
    let v = auth::call(Method::GET, &format!("groups/{group_id}/members?page={page}&size={PAGE}"), tokens, Value::Null).await?;
    // shortcut: log temporal para ver cómo manda el servidor el flag admin; sacarlo cuando se confirme el formato.
    eprintln!("[debug] /members: {v}");
    parse_members(&v)
}

/// Expulsa al usuario `user_id` del grupo; el servidor exige que el del token sea admin y borra sus pendientes del grupo.
pub async fn remove_user(tokens: &Tokens, group_id: &str, user_id: &str) -> Result<(), String> {
    auth::call(Method::DELETE, &format!("groups/{group_id}/remove-user/{user_id}"), tokens, Value::Null).await.map(|_| ())
}

/// Saca del grupo al usuario del token.
pub async fn exit(tokens: &Tokens, group_id: &str) -> Result<(), String> {
    auth::call(Method::POST, &format!("groups/{group_id}/exit"), tokens, Value::Null).await.map(|_| ())
}

fn member(m: &Value) -> Option<Member> {
    Some((m["id"].as_str().unwrap_or_default().to_owned(), m["nickname"].as_str()?.to_owned(), m["admin"] == true))
}

/// Lee una página de integrantes: una lista o una Page de Spring ({"content", "last"}).
pub fn parse_members(v: &Value) -> Result<(Vec<Member>, bool), String> {
    let list = v.get("content").unwrap_or(v).as_array().ok_or("Respuesta del servidor sin lista de integrantes.")?;
    // Sin "last", una página completa puede tener otra detrás.
    let more = v["last"].as_bool().map_or(list.len() == PAGE, |last| !last);
    Ok((list.iter().filter_map(member).collect(), more))
}

/// Campos del grupo como (nombre, valor) para mostrar. Las listas (los primeros integrantes) no: van en la lista paginada.
pub fn fields(v: &Value) -> Vec<(String, String)> {
    let Some(o) = v.as_object() else { return vec![] };
    o.iter()
        .filter(|(_, v)| !v.is_array())
        .map(|(k, v)| {
            let shown = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                v => v.to_string(),
            };
            (k.clone(), shown)
        })
        .collect()
}

/// `nickname` figura como admin entre los integrantes que trae /data (en cualquier lista del objeto).
pub fn is_admin(v: &Value, nickname: &str) -> bool {
    let lists = v.as_object().into_iter().flat_map(|o| o.values()).filter_map(Value::as_array);
    lists.flatten().filter_map(member).any(|(_, n, admin)| admin && n == nickname)
}
