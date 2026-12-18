# Paraph

Sign PDFs. Keep the originals.

A *paraph* is the flourish under a signature. This is a small signing platform:
one Rust binary, one SQLite file, four dependencies.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/editor-dark.png">
  <img src="docs/editor.png" alt="The Paraph editor: a sublease agreement signed and dated by its owner and signed by a guest, with saved signatures and the timestamp in a tray beside the page.">
</picture>

## Run it

You need [Rust](https://rustup.rs) 1.89 or newer. Nothing else: SQLite is
compiled in.

```bash
cargo run --release
```

Then open <http://127.0.0.1:7878>. Create an account, drop in a PDF, draw a
signature, click where it goes, download. A timestamp — today's date — goes on
the same way: pick it up, click the page. The toggle on its slip turns through
six ways of writing the date. Or make a signing link and send it to someone
else: they sign without an account.

The build leaves one file, `target/release/paraph`, about 4 MB. Copy it
anywhere and run it; the stylesheet, scripts and PDF viewer are inside it.

| Setting       | Default          |                                   |
| ------------- | ---------------- | --------------------------------- |
| `PARAPH_ADDR` | `127.0.0.1:7878` | where to listen                   |
| `PARAPH_DB`   | `paraph.db`      | the one file that holds everything |

Paraph speaks plain HTTP. On the internet, put it behind a TLS-terminating
proxy (Caddy, nginx) that sets `X-Forwarded-Proto`.

## The idea

**A signed document is computed, not stored.**

PDF allows a file to be extended by *appending* to it. So Paraph never rewrites
a document; signing is

```text
signed = original ++ delta
```

where the delta is a few hundred bytes of ink per signature. Three things
follow:

- **The original cannot be lost.** It is stored once, and a database trigger
  refuses any change to it. It is also a byte-for-byte prefix of every signed
  copy — cut a signed PDF at the original's length and you have the original.
- **There is nothing to keep in sync.** No "signed" file exists to go stale.
  Move a signature and the next download simply reflects it.
- **It is fast.** Producing a signed copy costs about a millisecond, whatever
  the size of the document, because nothing is re-encoded.

**A signature is ink, not an image.** It is kept as the pen strokes that made
it, in a text format you can read (`src/ink.rs`). The browser draws it as SVG;
the PDF gets real vector paths, sharp at any zoom. No image decoding anywhere.

**Saving ink and placing ink are different acts.**

| Noun          | What it is                                                         |
| ------------- | ------------------------------------------------------------------ |
| **document**  | an uploaded PDF, immutable                                         |
| **signature** | ink a user keeps, to reuse                                         |
| **placement** | ink on a page, a signature or a timestamp — with its own copy of the ink |

Because a placement carries its own ink, deleting or redrawing a saved
signature never alters anything already signed.

**A timestamp is ink too.** It is the date, never the time of day, written in
strokes by a small alphabet (`assets/clock.js`: the digits, and the letters the
months are made of) instead of by hand. So it is placed,
moved, saved and drawn into the PDF by the code that already handles
signatures; the server only records which placements are timestamps, so that
they are not counted as signatures.

**One primitive for sessions and links.** A *sealed token* is some claims, an
expiry and a MAC (`src/seal.rs`). A session cookie is a sealed token naming a
user; a signing link is a sealed token naming a document. Neither needs a
table. Inside the server both become a `Holder` and share every handler — a
link is just another way of holding a document.

## Reading the code

About 2,400 lines of Rust (a fifth of it tests) and 600 of JavaScript, meant to
be read in this order:

| File            | Job                                                         |
| --------------- | ----------------------------------------------------------- |
| `src/main.rs`   | open the database, start the workers                        |
| `src/http.rs`   | a request comes in, a reply goes out                        |
| `src/app.rs`    | the routes: everything Paraph does, in one `match`          |
| `src/db.rs`     | the schema and its queries                                  |
| `src/seal.rs`   | sealed tokens, passwords, randomness                        |
| `src/ink.rs`    | the ink format; ink → PDF path                              |
| `src/pdf.rs`    | read just enough PDF to append a signed update to it        |
| `src/ui.rs`     | the pages, as functions from data to HTML                   |
| `src/assets.rs` | the stylesheet and scripts, baked into the binary           |
| `assets/`       | `app.css`, `ink.js` (ink → SVG, the pad), `clock.js` (the date, as ink), `home.js`, `editor.js` |

There is no JSON, no template engine, no multipart parser, no async runtime and
no build step for the front end. Uploading a PDF sends the file as the request
body. The editor saves by sending *all* of its placements as lines of text, so
saving is idempotent.

The dependencies: `tiny_http` (HTTP), `rusqlite` (SQLite, compiled in), `ring`
(HMAC, PBKDF2, randomness), `miniz_oxide` (reading compressed PDFs). The
browser side vendors [pdf.js](https://mozilla.github.io/pdf.js/) 4.10 to draw
pages; it is embedded in the binary like everything else.

```bash
cargo test
```

## Honest limits

- These are *electronic* signatures — ink on a page, plus a record of who
  placed it. They are not certificate-based digital signatures (PAdES).
- Password-protected PDFs are refused at upload, with a message saying so.
- A timestamp shows the date on the signer's own device, as a date written by
  hand would. It is not proof of when something was signed.
- There is no email. You deliver signing links yourself.
- Documents cannot be deleted yet. That is deliberate for now: the first
  promise is that an original is never lost.

## License

[MIT](LICENSE). The two vendored pdf.js files in `assets/` are Mozilla's, under
the Apache License 2.0; their notice is at the top of each file.
