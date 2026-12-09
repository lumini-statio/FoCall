use rusqlite::{Connection, params};
use uuid::Uuid;

/// Mensaje guardado: (nickname del autor, texto, hora local "HH:MM").
pub type Saved = (String, String, String);

/// Abre (o crea) la base de mensajes, p. ej. "messages.db"; ":memory:" para tests.
pub fn open(path: &str) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    // La tabla de versiones anteriores (autor como user_id UUID, sin fecha) se aparta en vez de borrarse.
    let old: i64 = db.query_row("SELECT count(*) FROM pragma_table_info('messages') WHERE name = 'user_id'", [], |r| r.get(0))?;
    if old > 0 {
        db.execute_batch("ALTER TABLE messages RENAME TO messages_v1")?;
    }
    // id es un UUID v4 en texto; el orden de llegada sale del rowid. sent_at en UTC ("YYYY-MM-DD HH:MM:SS"); se pasa a hora local al leer.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS messages (
            id TEXT PRIMARY KEY,
            group_id TEXT NOT NULL,
            nickname TEXT NOT NULL,
            text TEXT NOT NULL,
            sent_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        CREATE INDEX IF NOT EXISTS messages_group ON messages (group_id);",
    )?;
    Ok(db)
}

/// Guarda el mensaje con la fecha `sent_at` (ISO 8601, la del servidor), o la actual si no vino o no se entiende. Devuelve la hora local "HH:MM".
pub fn save(db: &Connection, group_id: &str, nickname: &str, text: &str, sent_at: Option<&str>) -> rusqlite::Result<String> {
    db.query_row(
        "INSERT INTO messages (id, group_id, nickname, text, sent_at) VALUES (?1, ?2, ?3, ?4, COALESCE(datetime(?5), CURRENT_TIMESTAMP))
        RETURNING strftime('%H:%M', sent_at, 'localtime')",
        params![Uuid::new_v4().to_string(), group_id, nickname, text, sent_at],
        |r| r.get(0),
    )
}

/// Últimos `n` mensajes del grupo, del más viejo al más nuevo.
pub fn last(db: &Connection, group_id: &str, n: usize) -> rusqlite::Result<Vec<Saved>> {
    let mut st = db.prepare(
        "SELECT nickname, text, strftime('%H:%M', sent_at, 'localtime') FROM
            (SELECT rowid AS n, * FROM messages WHERE group_id = ?1 ORDER BY rowid DESC LIMIT ?2)
        ORDER BY n",
    )?;
    st.query_map(params![group_id, n as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect()
}

/// Cuántos mensajes (los más viejos) sacar de cada chat para que entre todos queden como mucho `cap`.
/// `lens` va del chat abierto hace más tiempo al más reciente: se descargan en ese orden.
pub fn trim(lens: &[usize], cap: usize) -> Vec<usize> {
    let mut extra = lens.iter().sum::<usize>().saturating_sub(cap);
    lens.iter()
        .map(|&l| {
            let d = l.min(extra);
            extra -= d;
            d
        })
        .collect()
}
