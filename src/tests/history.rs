use crate::history::{last, open, save, trim};

/// SQLite en memoria: no toca messages.db.
#[test]
fn guarda_y_carga_los_ultimos() {
    let db = open(":memory:").unwrap();
    for i in 0..5 {
        save(&db, "g", "ana", &format!("m{i}")).unwrap();
    }
    let time = save(&db, "otro", "beto", "x").unwrap();
    assert!(time.len() == 5 && time.as_bytes()[2] == b':', "{time}");
    let got = last(&db, "g", 3).unwrap();
    let texts: Vec<_> = got.iter().map(|(n, t, _)| (n.as_str(), t.as_str())).collect();
    assert_eq!(texts, [("ana", "m2"), ("ana", "m3"), ("ana", "m4")]);
    let id: String = db.query_row("SELECT id FROM messages LIMIT 1", [], |r| r.get(0)).unwrap();
    assert!(uuid::Uuid::parse_str(&id).is_ok(), "{id}");
}

#[test]
fn aparta_la_tabla_vieja() {
    let dir = std::env::temp_dir().join(format!("focall-history-{}.db", std::process::id()));
    let path = dir.to_str().unwrap();
    let _ = std::fs::remove_file(path);
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch("CREATE TABLE messages (id BLOB PRIMARY KEY, group_id BLOB NOT NULL, user_id BLOB NOT NULL, text TEXT NOT NULL); INSERT INTO messages VALUES (x'01', x'02', x'03', 'viejo');")
        .unwrap();
    let db = open(path).unwrap();
    save(&db, "g", "ana", "nuevo").unwrap();
    let old: String = db.query_row("SELECT text FROM messages_v1", [], |r| r.get(0)).unwrap();
    assert_eq!(old, "viejo");
    assert_eq!(last(&db, "g", 30).unwrap().len(), 1);
    drop(db);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn trim_descarga_primero_los_chats_viejos() {
    assert_eq!(trim(&[10, 20, 30], 50), [10, 0, 0]);
    assert_eq!(trim(&[5, 20, 30], 50), [5, 0, 0]);
    assert_eq!(trim(&[0, 30, 30], 50), [0, 10, 0]);
    assert_eq!(trim(&[10, 30], 50), [0, 0]);
    assert_eq!(trim(&[60], 50), [10]);
}
