//! Paraph — sign PDFs, keep the originals.
//!
//! One binary, one database file. The source reads top-down in this order:
//!
//! * `main`   — open the database, start the workers
//! * `http`   — a request comes in, a reply goes out
//! * `app`    — the routes: what Paraph does
//! * `db`     — what Paraph remembers
//! * `seal`   — sealed tokens (sessions and signing links), passwords
//! * `ink`    — a signature as pen strokes
//! * `pdf`    — signing as an append-only update to the original
//! * `ui`     — the pages
//! * `assets` — the stylesheet and scripts, baked in

mod app;
mod assets;
mod db;
mod http;
mod ink;
mod pdf;
mod seal;
mod ui;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::{env, process, thread};

use app::App;
use http::{Reply, Req};

fn main() {
    let addr = env::var("PARAPH_ADDR").unwrap_or_else(|_| "127.0.0.1:7878".into());
    let path = env::var("PARAPH_DB").unwrap_or_else(|_| "paraph.db".into());

    let secret = db::open(&path).and_then(|db| db::prepare(&db, &seal::random(32))).unwrap_or_else(|e| fail(&format!("cannot open {path}: {e}")));
    let app = Arc::new(App { assets: assets::Assets::load(), seal: seal::Seal::new(&secret) });
    let server = Arc::new(tiny_http::Server::http(&addr).unwrap_or_else(|e| fail(&format!("cannot listen on {addr}: {e}"))));
    println!("paraph is listening on http://{addr} — documents live in {path}");

    // Each worker owns a database connection; SQLite in WAL mode lets them read side by side.
    let workers = thread::available_parallelism().map_or(4, |n| n.get().max(4));
    let handles: Vec<_> = (0..workers)
        .map(|_| {
            let (app, server, path) = (app.clone(), server.clone(), path.clone());
            thread::spawn(move || {
                let db = db::open(&path).unwrap_or_else(|e| fail(&format!("cannot open {path}: {e}")));
                for mut rq in server.incoming_requests() {
                    let reply = match Req::read(&mut rq) {
                        Ok(req) => catch_unwind(AssertUnwindSafe(|| app::handle(&app, &db, &req))).unwrap_or_else(|_| Reply::text(500, "Something went wrong on our side.")),
                        Err(reply) => reply,
                    };
                    reply.send(rq);
                }
            })
        })
        .collect();
    for handle in handles {
        let _ = handle.join();
    }
}

fn fail(why: &str) -> ! {
    eprintln!("paraph: {why}");
    process::exit(1)
}
