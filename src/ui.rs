//! The pages, as functions from data to HTML.
//!
//! No template engine: four pages do not need one. Everything a person typed
//! passes through `esc` on its way into markup.

use crate::app::Holder;
use crate::db::{Document, Placement, Signature};

/// A paraph: the flourish under a signature. It draws itself on the front door.
const MONOGRAM: &str = r##"<svg class="monogram" viewBox="-40 -40 80 80" aria-hidden="true" fill="none" stroke="currentColor">
  <defs><ellipse id="loop" rx="30" ry="38"/><g id="petals"><use href="#loop"/><use href="#loop" transform="rotate(15)"/><use href="#loop" transform="rotate(30)"/></g></defs>
  <g stroke-width=".6"><use href="#petals"/><use href="#petals" transform="rotate(45)"/><use href="#petals" transform="rotate(90)"/><use href="#petals" transform="rotate(135)"/></g>
  <circle r="26"/>
  <path fill="currentColor" stroke="none" d="M-15 15q6 0 7-5l6-22q-7 1-10 7l-1-1q3-9 17-9c20 0 13 21-4 18l.4-1.5C12 3 17-14 3-13L-3 10q-1 4 5 4l-.4 1.5-17 1z"/>
</svg>"##;

const FLOURISH: &str = r#"<svg class="flourish" viewBox="0 0 200 24" aria-hidden="true"><path pathLength="1" d="M4 15C38 1 64 3 55 13S84 25 112 10s50-7 84 3"/></svg>"#;

pub fn esc(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn count(n: i64, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

fn shell(assets: &str, title: &str, class: &str, script: &str, body: &str) -> String {
    let script = match script {
        "" => String::new(),
        name => format!(r#"<script type="module" src="{assets}/{name}.js"></script>"#),
    };
    format!(
        r#"<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>{title} · Paraph</title>
<link rel="icon" href="{assets}/icon.svg">
<link rel="stylesheet" href="{assets}/app.css">
<body class="{class}">
{body}
{script}
"#,
        title = esc(title)
    )
}

pub fn door(assets: &str, email: &str, error: &str) -> String {
    let error = match error {
        "" => String::new(),
        why => format!(r#"<p class="error" role="alert">{}</p>"#, esc(why)),
    };
    let body = format!(
        r#"<main>
  {MONOGRAM}
  <h1 class="wordmark">Paraph{FLOURISH}</h1>
  <p class="lede">Sign documents. Keep the originals.</p>
  <form method="post" action="/session">
    {error}
    <label>Email<input type="email" name="email" value="{email}" required autofocus autocomplete="username"></label>
    <label>Password<input type="password" name="password" required minlength="8" autocomplete="current-password"></label>
    <button class="primary" name="intent" value="signin">Sign in</button>
    <button name="intent" value="signup">Create an account</button>
  </form>
</main>"#,
        email = esc(email)
    );
    shell(assets, "Sign in", "door", "", &body)
}

pub fn notice(assets: &str, title: &str, message: &str) -> String {
    let body = format!(
        r#"<main>
  {MONOGRAM}
  <h1 class="wordmark">Paraph</h1>
  <h2>{}</h2>
  <p class="lede">{}</p>
  <a class="button" href="/">Go to Paraph</a>
</main>"#,
        esc(title),
        esc(message)
    );
    shell(assets, title, "door", "", &body)
}

pub fn home(assets: &str, email: &str, documents: &[Document], signatures: &[Signature]) -> String {
    let rows: String = documents
        .iter()
        .map(|d| {
            let badge = match d.signatures {
                0 => r#"<span class="badge">Unsigned</span>"#.to_owned(),
                n => format!(r#"<span class="badge signed">{}</span>"#, count(n, "signature")),
            };
            format!(
                r#"<li><a href="/d/{id}"><span class="name">{name}</span><span class="meta">{pages} · <time datetime="{created}"></time></span>{badge}</a></li>"#,
                id = d.id,
                name = esc(&d.name),
                pages = count(d.pages, "page"),
                created = d.created,
            )
        })
        .collect();
    let rows = match rows.as_str() {
        "" => r#"<p class="empty">Nothing here yet. Your first document is one drop away.</p>"#.to_owned(),
        rows => format!(r#"<ul class="documents">{rows}</ul>"#),
    };
    let slips: String = signatures
        .iter()
        .map(|s| {
            format!(
                r#"<figure class="slip"><svg class="ink" data-ink="{ink}"></svg><figcaption>{name}<form method="post" action="/signatures/{id}/delete"><button class="quiet" aria-label="Delete {name}" title="Delete">×</button></form></figcaption></figure>"#,
                ink = esc(&s.ink),
                name = esc(&s.name),
                id = s.id,
            )
        })
        .collect();

    let body = format!(
        r#"<header class="bar">
  {MONOGRAM}
  <a class="wordmark" href="/">Paraph</a>
  <span class="spacer"></span>
  <span class="who">{email}</span>
  <form method="post" action="/logout"><button class="quiet">Sign out</button></form>
</header>
<main class="home">
  <section>
    <h2>Documents</h2>
    <label class="drop" id="drop">
      <input type="file" accept="application/pdf,.pdf" hidden>
      <svg viewBox="0 0 32 32" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"><path d="M6 24V2h13l7 7v15M19 2v7h7M16 30V14m-6 6 6-6 6 6"/></svg>
      <strong>Drop a PDF here</strong><span>or click to choose one</span>
    </label>
    {rows}
  </section>
  <aside>
    <h2>Signatures</h2>
    <p class="hint">Save a signature here, then place it on any document when you’re ready.</p>
    <div class="slips">{slips}<button class="slip new" id="new-signature">New signature</button></div>
  </aside>
</main>"#,
        email = esc(email)
    );
    shell(assets, "Documents", "", "home", &body)
}

pub fn editor(assets: &str, document: &Document, holder: &Holder, signatures: &[Signature], placements: &[Placement]) -> String {
    // The same line format the editor saves with; see `app::placement`.
    let lines = |mine: bool| -> String {
        placements
            .iter()
            .filter(|p| (p.via == holder.via) == mine)
            .map(|p| esc(&format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", p.page, p.rect[0], p.rect[1], p.rect[2], p.rect[3], p.kind, p.ink, p.signer)))
            .collect()
    };

    let mut signers: Vec<(&str, &str, i64)> = Vec::new();
    for p in placements.iter().filter(|p| p.kind == "signature") {
        match signers.iter_mut().find(|(via, name, _)| (*via, *name) == (&p.via, &p.signer)) {
            Some(entry) => entry.2 += 1,
            None => signers.push((&p.via, &p.signer, 1)),
        }
    }
    let signed_by = match signers.iter().map(|(_, name, n)| format!("<li>{}<span>{}</span></li>", esc(name), count(*n, "signature"))).collect::<String>() {
        list if list.is_empty() => String::new(),
        list => format!(r#"<h2>Signed by</h2><ul class="signers">{list}</ul>"#),
    };

    let slips: String = signatures
        .iter()
        .map(|s| format!(r#"<button class="slip" data-ink="{ink}"><svg class="ink" data-ink="{ink}"></svg><span>{name}</span></button>"#, ink = esc(&s.ink), name = esc(&s.name)))
        .collect();

    let base = &holder.base;
    let (role, lead, share, heading, hint, draw) = match holder.owner {
        true => (
            "owner",
            r#"<a class="back" href="/" aria-label="Back to documents">←</a>"#,
            r#"<button id="share">Signing link</button>"#,
            "Signatures",
            "Choose a signature or the timestamp, then click the page where it belongs.",
            "New signature",
        ),
        false => (
            "guest",
            r#"<span class="wordmark">Paraph</span>"#,
            "",
            "Your signature",
            "You have been asked to sign this document. Draw your signature, then click the page where it belongs.",
            "Draw your signature",
        ),
    };
    let signer = placements.iter().find(|p| !holder.owner && p.via == holder.via).map_or("", |p| &p.signer);

    let body = format!(
        r#"<header class="bar">
  {lead}
  <h1 class="title">{name}</h1>
  <span class="status" id="status" role="status"></span>
  <span class="spacer"></span>
  {share}
  <a class="button" href="{base}/original.pdf?download">Original</a>
  <a class="button primary" id="download" href="{base}/signed.pdf">Download signed</a>
</header>
<main class="editor" id="editor" data-base="{base}" data-role="{role}" data-signer="{signer}">
  <div class="desk" id="desk"><p class="loading">Opening…</p></div>
  <aside class="tray">
    <h2>{heading}</h2>
    <p class="hint">{hint}</p>
    <div class="slips" id="slips">{slips}</div>
    <button id="draw">{draw}</button>
    {signed_by}
    <p class="fingerprint" title="SHA-256 of the original file: {sha}">The original is kept untouched.<br>{pages} · <code>{short}</code></p>
  </aside>
</main>
<pre hidden id="mine">{mine}</pre>
<pre hidden id="theirs">{theirs}</pre>"#,
        name = esc(&document.name),
        signer = esc(signer),
        sha = document.sha256,
        short = &document.sha256[..document.sha256.len().min(16)],
        pages = count(document.pages, "page"),
        mine = lines(true),
        theirs = lines(false),
    );
    shell(assets, &document.name, "", "editor", &body)
}
