use reqwest::Method;
use serde_json::json;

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
