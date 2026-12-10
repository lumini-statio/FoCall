use serde_json::json;

use crate::groups::{PAGE, fields, is_admin, parse_members};

#[test]
fn parse_members_lista_o_page_de_spring() {
    let page = json!({ "content": [{ "id": "u1", "nickname": "ana", "admin": true }, { "nickname": "luis" }, { "id": "sin nickname" }], "last": false });
    assert_eq!(parse_members(&page).unwrap(), (vec![("u1".into(), "ana".into(), true), ("".into(), "luis".into(), false)], true));
    let full: Vec<_> = (0..PAGE).map(|i| json!({ "id": i.to_string(), "nickname": "x" })).collect();
    assert!(parse_members(&json!(full)).unwrap().1, "sin last, una página completa puede tener más");
    assert!(!parse_members(&json!([{ "id": "u1", "nickname": "ana" }])).unwrap().1);
    assert!(parse_members(&json!({})).is_err());
}

#[test]
fn fields_y_admin() {
    let v = json!({ "name": "g", "description": null, "createdAt": "2026-12-01", "count": 3,
        "members": [{ "id": "u1", "nickname": "ana", "admin": true }, { "id": "u2", "nickname": "luis", "admin": false }] });
    assert_eq!(fields(&v), [("count".into(), "3".into()), ("createdAt".into(), "2026-12-01".into()), ("description".into(), "".into()), ("name".into(), "g".into())], "sin la lista de integrantes");
    assert!(is_admin(&v, "ana"));
    assert!(!is_admin(&v, "luis"));
    assert!(!is_admin(&v, "otro"));
}

#[test]
fn parse_members_con_el_formato_del_servidor() {
    let v = json!([
        { "id": "a92e", "nickname": "beto", "name": null, "connected": false, "admin": false },
        { "id": "b11f", "nickname": "ana", "name": "Ana", "connected": true, "admin": true }
    ]);
    assert_eq!(parse_members(&v).unwrap().0, [("a92e".into(), "beto".into(), false), ("b11f".into(), "ana".into(), true)]);
}
