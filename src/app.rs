//! What Paraph does, as one table of routes.
//!
//! A document can be held two ways: by its owner, signed in, at `/d/<id>`; or
//! by anyone carrying a signing link, at `/s/<token>`. Both arrive at the same
//! `document` handler as a `Holder`, and from there the code is shared — a
//! link is simply another way of holding a document.

use rusqlite::Connection;

use crate::assets::Assets;
use crate::db::{self, Document, User};
use crate::http::{Reply, Req};
use crate::ink::Ink;
use crate::pdf::{self, Stamp};
use crate::seal::{self, Seal};
use crate::ui;

pub struct App {
    pub assets: Assets,
    pub seal: Seal,
}

/// Whoever is looking at a document, and how they came by it.
pub struct Holder {
    pub owner: bool,
    /// Marks this holder's placements: empty for the owner, the link's nonce for a guest.
    pub via: String,
    /// The URL prefix this holder reaches the document through.
    pub base: String,
    /// The owner's email. A guest tells us their name when they sign.
    pub name: String,
}

const COOKIE: &str = "paraph";
const SESSION_TTL: u64 = 30 * 24 * 3600;
const LINK_TTL: u64 = 7 * 24 * 3600;
const MAX_PLACEMENTS: usize = 500;

/// Handlers answer with a reply either way, so `?` can end a request early.
type Res = Result<Reply, Reply>;

struct Cx<'a> {
    app: &'a App,
    db: &'a Connection,
    rq: &'a Req,
}

pub fn handle(app: &App, db: &Connection, rq: &Req) -> Reply {
    route(&Cx { app, db, rq }).unwrap_or_else(|reply| reply)
}

fn route(cx: &Cx) -> Res {
    let Cx { app, db, rq } = *cx;
    let path: Vec<&str> = rq.path.split('/').filter(|part| !part.is_empty()).collect();
    let method = rq.method.as_str();

    if let ("GET", ["assets", _, name]) = (method, &path[..]) {
        return app.assets.serve(name, rq.accepts_gzip).ok_or_else(|| cx.notice(404, "Not found", "There is nothing at this address."));
    }
    if method != "GET" && !rq.is_same_origin() {
        return Err(Reply::text(403, "This request came from another site."));
    }

    let user = match rq.cookie(COOKIE).and_then(|token| app.seal.open("session", token)) {
        Some(claims) => db::user_by_id(db, claims[0].parse().unwrap_or(0))?,
        None => None,
    };

    match (method, &path[..], &user) {
        ("GET", [], None) => Ok(Reply::html(200, ui::door(&app.assets.base, "", ""))),
        ("GET", [], Some(user)) => {
            Ok(Reply::html(200, ui::home(&app.assets.base, &user.email, &db::documents(db, user.id)?, &db::signatures(db, user.id)?)))
        }
        ("POST", ["session"], _) => cx.enter(),
        ("POST", ["logout"], _) => Ok(Reply::redirect("/").header("Set-Cookie", cookie("", 0, rq.secure))),

        ("POST", ["documents"], Some(user)) => cx.upload(user),
        ("POST", ["signatures"], Some(user)) => cx.keep_signature(user),
        ("POST", ["signatures", id, "delete"], Some(user)) => {
            db::remove_signature(db, user.id, id.parse().unwrap_or(0))?;
            Ok(Reply::redirect("/"))
        }

        (_, ["d", id, rest @ ..], Some(user)) => {
            let missing = || cx.notice(404, "Not found", "That document does not exist, or is not yours.");
            let document = db::document(db, id)?.filter(|d| d.user_id == user.id).ok_or_else(missing)?;
            let holder = Holder { owner: true, via: String::new(), base: format!("/d/{id}"), name: user.email.clone() };
            cx.document(&document, &holder, rest)
        }
        (_, ["s", token, rest @ ..], _) => {
            let expired = || cx.notice(410, "This link has expired", "Signing links last a week. Ask whoever sent it for a new one.");
            let claims = app.seal.open("link", token).ok_or_else(expired)?;
            let document = db::document(db, &claims[0])?.ok_or_else(expired)?;
            let holder = Holder { owner: false, via: claims[1].clone(), base: format!("/s/{token}"), name: String::new() };
            cx.document(&document, &holder, rest)
        }

        ("GET", _, None) => Ok(Reply::redirect("/")),
        (_, _, None) => Err(Reply::text(401, "Your session has ended. Sign in again.")),
        _ => Err(cx.notice(404, "Not found", "There is nothing at this address.")),
    }
}

impl Cx<'_> {
    /// Sign in, or sign up: the same form, two buttons.
    fn enter(&self) -> Res {
        let Cx { app, db, rq } = *self;
        let email = rq.field("email").unwrap_or_default().trim().to_lowercase();
        let password = rq.field("password").unwrap_or_default();
        let retry = |why: &str| Err(Reply::html(422, ui::door(&app.assets.base, &email, why)));

        let user_id = if rq.field("intent").as_deref() == Some("signup") {
            if !email.contains('@') || email.len() > 254 {
                return retry("Enter a valid email address.");
            }
            if password.chars().count() < 8 {
                return retry("Choose a password of at least 8 characters.");
            }
            let (salt, hash) = seal::hash_password(&password);
            match db::add_user(db, &email, &salt, &hash)? {
                Some(id) => id,
                None => return retry("That email already has an account. Sign in instead."),
            }
        } else {
            match db::user_by_email(db, &email)? {
                Some(user) if seal::check_password(&password, &user.salt, &user.hash) => user.id,
                _ => return retry("Wrong email or password."),
            }
        };

        let token = app.seal.seal("session", &[&user_id.to_string()], SESSION_TTL);
        Ok(Reply::redirect("/").header("Set-Cookie", cookie(&token, SESSION_TTL, rq.secure)))
    }

    /// The request body *is* the PDF: no multipart, no temp files.
    fn upload(&self, user: &User) -> Res {
        let pages = pdf::page_count(&self.rq.body).map_err(|e| Reply::text(422, sentence(e.0)))?;
        let name = clean(&self.rq.param("name").unwrap_or_default(), 120);
        let name = if name.is_empty() { "Untitled.pdf".to_owned() } else { name };
        let id = seal::id(8);
        db::add_document(self.db, &id, user.id, &name, pages, &seal::sha256(&self.rq.body), &self.rq.body)?;
        Ok(Reply::text(201, format!("/d/{id}")))
    }

    fn keep_signature(&self, user: &User) -> Res {
        let ink = std::str::from_utf8(&self.rq.body).ok().filter(|ink| Ink::parse(ink).is_some());
        let ink = ink.ok_or_else(|| Reply::text(422, "That signature could not be read."))?;
        let name = clean(&self.rq.param("name").unwrap_or_default(), 80);
        db::add_signature(self.db, user.id, if name.is_empty() { "Signature" } else { &name }, ink)?;
        Ok(Reply::text(201, "kept"))
    }

    fn document(&self, document: &Document, holder: &Holder, rest: &[&str]) -> Res {
        let Cx { app, db, rq } = *self;
        match (rq.method.as_str(), rest) {
            ("GET", []) => {
                let signatures = if holder.owner { db::signatures(db, document.user_id)? } else { vec![] };
                let placements = db::placements(db, &document.id)?;
                Ok(Reply::html(200, ui::editor(&app.assets.base, document, holder, &signatures, &placements)))
            }

            // An original never changes, so its fingerprint is a perfect cache key.
            ("GET", ["original.pdf"]) => {
                let etag = format!("\"{}\"", document.sha256);
                let reply = match rq.if_none_match.as_deref() == Some(&etag) {
                    true => Reply::new(304, "application/pdf", vec![]),
                    false => Reply::pdf(db::original(db, &document.id)?, &document.name, rq.param("download").is_some()),
                };
                Ok(reply.header("ETag", etag).header("Cache-Control", "private, no-cache"))
            }

            // A signed copy is not stored anywhere. It is the original plus its placements, computed now.
            ("GET", ["signed.pdf"]) => {
                let placements = db::placements(db, &document.id)?;
                let inked: Vec<_> = placements.iter().filter_map(|p| Some((p, Ink::parse(&p.ink)?))).collect();
                let stamps: Vec<_> = inked.iter().map(|(p, ink)| Stamp { page: p.page as usize, rect: p.rect, ink }).collect();
                let signed = pdf::sign(&db::original(db, &document.id)?, &stamps).map_err(|e| Reply::text(500, sentence(e.0)))?;
                let stem = document.name.strip_suffix(".pdf").unwrap_or(&document.name);
                Ok(Reply::pdf(signed, &format!("{stem} (signed).pdf"), true))
            }

            ("PUT", ["placements"]) => {
                let unreadable = || Reply::text(422, "Those placements could not be read.");
                let text = std::str::from_utf8(&rq.body).map_err(|_| unreadable())?;
                let rows = text.lines().map(|line| placement(line, document.pages)).collect::<Option<Vec<_>>>();
                let rows = rows.filter(|rows| rows.len() <= MAX_PLACEMENTS).ok_or_else(unreadable)?;
                let guest = clean(&rq.param("by").unwrap_or_default(), 80);
                let signer = match (holder.owner, guest.is_empty()) {
                    (true, _) => &holder.name,
                    (false, false) => &guest,
                    (false, true) => "Guest",
                };
                db::replace_placements(db, &document.id, &holder.via, signer, &rows)?;
                Ok(Reply::text(200, "saved"))
            }

            // Sealing a link stores nothing. The nonce keeps each guest's signatures apart.
            ("POST", ["link"]) if holder.owner => {
                let token = app.seal.seal("link", &[&document.id, &seal::id(6)], LINK_TTL);
                Ok(Reply::text(201, format!("/s/{token}")))
            }

            _ => Err(self.notice(404, "Not found", "There is nothing at this address.")),
        }
    }

    fn notice(&self, status: u16, title: &str, message: &str) -> Reply {
        Reply::html(status, ui::notice(&self.app.assets.base, title, message))
    }
}

/// One line of the placements format: `page ⇥ x ⇥ y ⇥ w ⇥ h ⇥ kind ⇥ ink`.
fn placement(line: &str, pages: i64) -> Option<(i64, [f64; 4], &str, &str)> {
    let fields: Vec<&str> = line.split('\t').collect();
    let &[page, x, y, w, h, kind, ink] = fields.as_slice() else { return None };
    let page = page.parse().ok().filter(|page| (0..pages).contains(page))?;
    let [x, y, w, h] = [x, y, w, h].map(|n| n.parse::<f64>().ok().filter(|n| n.is_finite()));
    let rect = [x?, y?, w?, h?];
    let [x, y, w, h] = rect;
    let on_page = x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0 && x + w <= 1.001 && y + h <= 1.001;
    let known = matches!(kind, "signature" | "timestamp");
    (on_page && known && Ink::parse(ink).is_some()).then_some((page, rect, kind, ink))
}

fn cookie(value: &str, max_age: u64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{COOKIE}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}")
}

/// Tidy text a person typed: one line, no control characters, not too long.
fn clean(text: &str, max: usize) -> String {
    let kept: String = text.chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\')).take(max).collect();
    kept.trim().to_owned()
}

/// "that file is not a PDF" → "That file is not a PDF."
fn sentence(fragment: &str) -> String {
    let mut chars = fragment.chars();
    chars.next().map_or_else(String::new, |first| format!("{}{}.", first.to_uppercase(), chars.as_str()))
}

impl From<rusqlite::Error> for Reply {
    fn from(error: rusqlite::Error) -> Reply {
        eprintln!("database: {error}");
        Reply::text(500, "Something went wrong on our side.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placements_must_sit_on_a_page_that_exists() {
        let ink = "600 200 24;10,10 20,20";
        assert!(placement(&format!("0\t0.1\t0.2\t0.3\t0.05\tsignature\t{ink}"), 2).is_some());
        assert!(placement(&format!("1\t0.1\t0.2\t0.3\t0.05\ttimestamp\t{ink}"), 2).is_some());
        assert!(placement(&format!("0\t0.1\t0.2\t0.3\t0.05\tdoodle\t{ink}"), 2).is_none(), "no such kind");
        assert!(placement(&format!("2\t0.1\t0.2\t0.3\t0.05\tsignature\t{ink}"), 2).is_none(), "no such page");
        assert!(placement(&format!("0\t0.9\t0.2\t0.3\t0.05\tsignature\t{ink}"), 2).is_none(), "off the right edge");
        assert!(placement(&format!("0\tNaN\t0.2\t0.3\t0.05\tsignature\t{ink}"), 2).is_none());
        assert!(placement("0\t0.1\t0.2\t0.3\t0.05\tsignature\tnot ink", 2).is_none());
        assert!(placement("", 2).is_none());
    }

    #[test]
    fn tidies_text() {
        assert_eq!(clean("  ../../etc/Lease\n.pdf ", 120), "....etcLease.pdf");
        assert_eq!(clean("abcdef", 3), "abc");
        assert_eq!(sentence("that file is not a PDF"), "That file is not a PDF.");
    }
}
