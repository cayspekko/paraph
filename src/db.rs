//! Everything Paraph remembers lives in one SQLite file — the PDFs included.
//!
//! Three nouns, three tables:
//!
//! * a **document** is an uploaded PDF. Its bytes are written once and a
//!   trigger refuses every later change, so the original cannot be lost;
//! * a **signature** is ink a user keeps, to use again and again;
//! * a **placement** is ink on a page: a signature, or a timestamp. It carries
//!   its own copy of the ink, so editing or deleting a saved signature never
//!   alters a signed document.
//!
//! There is no table of signed PDFs. A signed copy is computed on request from
//! a document and its placements (see `pdf::sign`).

use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Result, params};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value BLOB NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS users (
    id      INTEGER PRIMARY KEY,
    email   TEXT NOT NULL UNIQUE COLLATE NOCASE,
    salt    BLOB NOT NULL,
    hash    BLOB NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE TABLE IF NOT EXISTS documents (
    id      TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id),
    name    TEXT NOT NULL,
    pages   INTEGER NOT NULL,
    sha256  TEXT NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch()),
    pdf     BLOB NOT NULL  -- last, so listing documents never touches it
);
CREATE INDEX IF NOT EXISTS documents_by_user ON documents (user_id, created);

CREATE TRIGGER IF NOT EXISTS originals_are_immutable
BEFORE UPDATE OF id, pdf, sha256, pages ON documents
BEGIN
    SELECT RAISE(ABORT, 'an original document can never be changed');
END;

CREATE TABLE IF NOT EXISTS signatures (
    id      INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id),
    name    TEXT NOT NULL,
    ink     TEXT NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX IF NOT EXISTS signatures_by_user ON signatures (user_id);

CREATE TABLE IF NOT EXISTS placements (
    id          INTEGER PRIMARY KEY,
    document_id TEXT NOT NULL REFERENCES documents(id),
    via         TEXT NOT NULL,  -- '' when placed by the owner, else the signing link's nonce
    signer      TEXT NOT NULL,
    page        INTEGER NOT NULL,
    x REAL NOT NULL, y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL,
    ink         TEXT NOT NULL,
    created     INTEGER NOT NULL DEFAULT (unixepoch()),
    kind        TEXT NOT NULL DEFAULT 'signature'  -- or 'timestamp'
);
CREATE INDEX IF NOT EXISTS placements_by_document ON placements (document_id);
";

pub fn open(path: &str) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(10))?;
    db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
    Ok(db)
}

/// Create the schema if needed and return the server's secret, minting it on first run.
pub fn prepare(db: &Connection, fresh_secret: &[u8]) -> Result<Vec<u8>> {
    db.execute_batch(SCHEMA)?;
    // A database from before timestamps: everything placed in it so far is a signature.
    if db.prepare("SELECT kind FROM placements LIMIT 0").is_err() {
        db.execute_batch("ALTER TABLE placements ADD COLUMN kind TEXT NOT NULL DEFAULT 'signature'")?;
    }
    db.execute("INSERT OR IGNORE INTO meta (key, value) VALUES ('secret', ?1)", [fresh_secret])?;
    db.query_row("SELECT value FROM meta WHERE key = 'secret'", [], |row| row.get(0))
}

// ─── Users ───────────────────────────────────────────────────────────────────

pub struct User {
    pub id: i64,
    pub email: String,
    pub salt: Vec<u8>,
    pub hash: Vec<u8>,
}

/// The new user's id, or `None` if the email is already taken.
pub fn add_user(db: &Connection, email: &str, salt: &[u8], hash: &[u8]) -> Result<Option<i64>> {
    let added = db.execute("INSERT OR IGNORE INTO users (email, salt, hash) VALUES (?1, ?2, ?3)", params![email, salt, hash])?;
    Ok((added == 1).then(|| db.last_insert_rowid()))
}

pub fn user_by_email(db: &Connection, email: &str) -> Result<Option<User>> {
    user(db, "email = ?1", email)
}

pub fn user_by_id(db: &Connection, id: i64) -> Result<Option<User>> {
    user(db, "id = ?1", id)
}

fn user(db: &Connection, condition: &str, value: impl rusqlite::ToSql) -> Result<Option<User>> {
    db.prepare_cached(&format!("SELECT id, email, salt, hash FROM users WHERE {condition}"))?
        .query_row([value], |r| Ok(User { id: r.get(0)?, email: r.get(1)?, salt: r.get(2)?, hash: r.get(3)? }))
        .optional()
}

// ─── Documents ───────────────────────────────────────────────────────────────

/// A document without its bytes.
pub struct Document {
    pub id: String,
    pub user_id: i64,
    pub name: String,
    pub pages: i64,
    pub sha256: String,
    pub created: i64,
    pub signatures: i64,
}

const DOCUMENT: &str = "
    SELECT id, user_id, name, pages, sha256, created,
           (SELECT count(*) FROM placements WHERE document_id = documents.id AND kind = 'signature')
    FROM documents";

fn document_row(r: &rusqlite::Row) -> Result<Document> {
    Ok(Document { id: r.get(0)?, user_id: r.get(1)?, name: r.get(2)?, pages: r.get(3)?, sha256: r.get(4)?, created: r.get(5)?, signatures: r.get(6)? })
}

pub fn add_document(db: &Connection, id: &str, user_id: i64, name: &str, pages: usize, sha256: &str, pdf: &[u8]) -> Result<()> {
    db.execute(
        "INSERT INTO documents (id, user_id, name, pages, sha256, pdf) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, user_id, name, pages as i64, sha256, pdf],
    )?;
    Ok(())
}

pub fn documents(db: &Connection, user_id: i64) -> Result<Vec<Document>> {
    db.prepare_cached(&format!("{DOCUMENT} WHERE user_id = ?1 ORDER BY created DESC, rowid DESC"))?
        .query_map([user_id], document_row)?
        .collect()
}

pub fn document(db: &Connection, id: &str) -> Result<Option<Document>> {
    db.prepare_cached(&format!("{DOCUMENT} WHERE id = ?1"))?.query_row([id], document_row).optional()
}

/// The original bytes, exactly as uploaded.
pub fn original(db: &Connection, id: &str) -> Result<Vec<u8>> {
    db.prepare_cached("SELECT pdf FROM documents WHERE id = ?1")?.query_row([id], |r| r.get(0))
}

// ─── Signatures ──────────────────────────────────────────────────────────────

pub struct Signature {
    pub id: i64,
    pub name: String,
    pub ink: String,
}

pub fn add_signature(db: &Connection, user_id: i64, name: &str, ink: &str) -> Result<()> {
    db.execute("INSERT INTO signatures (user_id, name, ink) VALUES (?1, ?2, ?3)", params![user_id, name, ink])?;
    Ok(())
}

pub fn signatures(db: &Connection, user_id: i64) -> Result<Vec<Signature>> {
    db.prepare_cached("SELECT id, name, ink FROM signatures WHERE user_id = ?1 ORDER BY id")?
        .query_map([user_id], |r| Ok(Signature { id: r.get(0)?, name: r.get(1)?, ink: r.get(2)? }))?
        .collect()
}

pub fn remove_signature(db: &Connection, user_id: i64, id: i64) -> Result<()> {
    db.execute("DELETE FROM signatures WHERE id = ?1 AND user_id = ?2", [id, user_id])?;
    Ok(())
}

// ─── Placements ──────────────────────────────────────────────────────────────

pub struct Placement {
    pub via: String,
    pub signer: String,
    pub page: i64,
    pub rect: [f64; 4],
    pub kind: String,
    pub ink: String,
}

pub fn placements(db: &Connection, document_id: &str) -> Result<Vec<Placement>> {
    db.prepare_cached("SELECT via, signer, page, x, y, w, h, kind, ink FROM placements WHERE document_id = ?1 ORDER BY id")?
        .query_map([document_id], |r| {
            Ok(Placement { via: r.get(0)?, signer: r.get(1)?, page: r.get(2)?, rect: [r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?], kind: r.get(7)?, ink: r.get(8)? })
        })?
        .collect()
}

/// Replace everything one holder has placed on a document, all at once.
/// Saving the whole set makes the editor's autosave idempotent: last write wins.
pub fn replace_placements(db: &Connection, document_id: &str, via: &str, signer: &str, placements: &[(i64, [f64; 4], &str, &str)]) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute("DELETE FROM placements WHERE document_id = ?1 AND via = ?2", [document_id, via])?;
    let mut insert = tx.prepare_cached("INSERT INTO placements (document_id, via, signer, page, x, y, w, h, kind, ink) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)")?;
    for &(page, [x, y, w, h], kind, ink) in placements {
        insert.execute(params![document_id, via, signer, page, x, y, w, h, kind, ink])?;
    }
    drop(insert);
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> Connection {
        let db = open(":memory:").unwrap();
        prepare(&db, b"secret").unwrap();
        db
    }

    #[test]
    fn the_secret_is_minted_once() {
        let db = fresh();
        assert_eq!(prepare(&db, b"another").unwrap(), b"secret");
    }

    #[test]
    fn emails_are_unique_whatever_their_case() {
        let db = fresh();
        assert!(add_user(&db, "ada@example.com", b"s", b"h").unwrap().is_some());
        assert!(add_user(&db, "Ada@Example.com", b"s", b"h").unwrap().is_none());
        assert!(user_by_email(&db, "ADA@example.com").unwrap().is_some());
    }

    #[test]
    fn an_original_can_never_be_changed() {
        let db = fresh();
        let user = add_user(&db, "ada@example.com", b"s", b"h").unwrap().unwrap();
        add_document(&db, "doc", user, "Lease.pdf", 2, "abc", b"%PDF-original").unwrap();

        let tamper = db.execute("UPDATE documents SET pdf = x'00' WHERE id = 'doc'", []);
        assert!(tamper.unwrap_err().to_string().contains("can never be changed"));
        assert_eq!(original(&db, "doc").unwrap(), b"%PDF-original");

        // Renaming is fine: the name is a label, not the document.
        db.execute("UPDATE documents SET name = 'Lease (final).pdf' WHERE id = 'doc'", []).unwrap();
    }

    #[test]
    fn an_older_database_learns_that_its_placements_are_signatures() {
        let db = fresh();
        let user = add_user(&db, "ada@example.com", b"s", b"h").unwrap().unwrap();
        add_document(&db, "doc", user, "Lease.pdf", 1, "abc", b"%PDF").unwrap();
        db.execute_batch("ALTER TABLE placements DROP COLUMN kind").unwrap();
        db.execute("INSERT INTO placements (document_id, via, signer, page, x, y, w, h, ink) VALUES ('doc', '', 'ada', 0, 0, 0, 1, 1, 'ink')", []).unwrap();

        prepare(&db, b"secret").unwrap();
        assert_eq!(placements(&db, "doc").unwrap()[0].kind, "signature");
    }

    #[test]
    fn each_holder_replaces_only_their_own_placements() {
        let db = fresh();
        let user = add_user(&db, "ada@example.com", b"s", b"h").unwrap().unwrap();
        add_document(&db, "doc", user, "Lease.pdf", 2, "abc", b"%PDF").unwrap();
        let spot = [0.1, 0.2, 0.3, 0.05];

        replace_placements(&db, "doc", "", "ada@example.com", &[(0, spot, "signature", "ink-a"), (1, spot, "timestamp", "ink-t")]).unwrap();
        replace_placements(&db, "doc", "nonce", "Grace", &[(1, spot, "signature", "ink-g")]).unwrap();
        assert_eq!(placements(&db, "doc").unwrap().len(), 3);
        assert_eq!(document(&db, "doc").unwrap().unwrap().signatures, 2, "a timestamp is not a signature");

        replace_placements(&db, "doc", "", "ada@example.com", &[]).unwrap();
        let left = placements(&db, "doc").unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].signer.as_str(), left[0].ink.as_str()), ("Grace", "ink-g"));
    }
}
