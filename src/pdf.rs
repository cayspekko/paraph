//! Just enough PDF to sign one.
//!
//! Paraph never rewrites a document. The PDF format lets a file be extended by
//! appending an *incremental update*: a few new objects, a cross-reference
//! section that points back at the previous one, and a fresh `%%EOF`. So
//! signing is append-only:
//!
//! ```text
//! signed = original ++ delta
//! ```
//!
//! The original is a byte-for-byte prefix of every signed copy, and the delta
//! is tiny: for each signed page, one content stream of ink and a new version
//! of the page object that mentions it.
//!
//! The file is in three parts, top to bottom:
//!   1. objects and a lexer for them,
//!   2. a reader that follows the cross-reference chain to the pages,
//!   3. `sign`, which writes the update.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::rc::Rc;

use crate::ink::Ink;

/// Blue-black, like a fountain pen. Mirrors `--ink` in `assets/app.css`.
const INK_RGB: &str = "0.102 0.125 0.251";

#[derive(Debug)]
pub struct Error(pub &'static str);

pub type Result<T> = std::result::Result<T, Error>;

fn bad<T>(why: &'static str) -> Result<T> {
    Err(Error(why))
}

// ─── 1. Objects ──────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub enum Obj {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Str(Vec<u8>),
    Name(String),
    Array(Vec<Obj>),
    Dict(Dict),
    Ref(u32, u16),
}

/// A dictionary that remembers the order it was written in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dict(Vec<(String, Obj)>);

impl Dict {
    fn get(&self, key: &str) -> Option<&Obj> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn int(&self, key: &str) -> Option<i64> {
        match self.get(key) {
            Some(&Obj::Int(n)) => Some(n),
            _ => None,
        }
    }

    fn set(&mut self, key: &str, value: Obj) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key.to_owned(), value)),
        }
    }
}

impl Obj {
    fn number(&self) -> Option<f64> {
        match *self {
            Obj::Int(n) => Some(n as f64),
            Obj::Real(n) => Some(n),
            _ => None,
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Obj::Null => out.extend(b"null"),
            Obj::Bool(b) => out.extend(if *b { &b"true"[..] } else { b"false" }),
            Obj::Int(n) => out.extend(n.to_string().bytes()),
            Obj::Real(n) => out.extend(n.to_string().bytes()),
            Obj::Ref(num, rev) => out.extend(format!("{num} {rev} R").bytes()),
            Obj::Str(bytes) => {
                out.push(b'<');
                out.extend(bytes.iter().flat_map(|b| format!("{b:02X}").into_bytes()));
                out.push(b'>');
            }
            Obj::Name(name) => {
                out.push(b'/');
                for c in name.chars().map(|c| c as u8) {
                    match c {
                        b'#' => out.extend(b"#23"),
                        c if c <= b' ' || c > b'~' || is_delimiter(c) => out.extend(format!("#{c:02X}").bytes()),
                        c => out.push(c),
                    }
                }
            }
            Obj::Array(items) => {
                out.push(b'[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(b' ');
                    }
                    item.write(out);
                }
                out.push(b']');
            }
            Obj::Dict(dict) => {
                out.extend(b"<<");
                for (key, value) in &dict.0 {
                    Obj::Name(key.clone()).write(out);
                    out.push(b' ');
                    value.write(out);
                }
                out.extend(b">>");
            }
        }
    }
}

const fn is_space(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

const fn is_delimiter(c: u8) -> bool {
    matches!(c, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

struct Lexer<'a> {
    src: &'a [u8],
    at: usize,
    depth: u8,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a [u8], at: usize) -> Self {
        Lexer { src, at: at.min(src.len()), depth: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.at).copied()
    }

    fn next(&mut self) -> Result<u8> {
        let c = self.peek().ok_or(Error("the PDF ends unexpectedly"))?;
        self.at += 1;
        Ok(c)
    }

    fn skip_space(&mut self) {
        while let Some(c) = self.peek() {
            match c {
                b'%' => while !matches!(self.peek(), None | Some(b'\n' | b'\r')) {
                    self.at += 1;
                },
                c if is_space(c) => self.at += 1,
                _ => break,
            }
        }
    }

    /// Skip whitespace, then consume `word` if it comes next.
    fn eat(&mut self, word: &[u8]) -> bool {
        self.skip_space();
        let found = self.src[self.at..].starts_with(word);
        if found {
            self.at += word.len();
        }
        found
    }

    /// A run of ordinary characters: a number, a keyword, the body of a name.
    fn word(&mut self) -> &'a [u8] {
        let start = self.at;
        while self.peek().is_some_and(|c| !is_space(c) && !is_delimiter(c)) {
            self.at += 1;
        }
        &self.src[start..self.at]
    }

    fn int(&mut self) -> Result<usize> {
        self.skip_space();
        let word = self.word();
        std::str::from_utf8(word).ok().and_then(|w| w.parse().ok()).ok_or(Error("expected a number"))
    }

    fn object(&mut self) -> Result<Obj> {
        self.skip_space();
        match self.peek().ok_or(Error("the PDF ends unexpectedly"))? {
            b'/' => Ok(Obj::Name(self.name())),
            b'(' => self.string().map(Obj::Str),
            b'[' | b'<' => {
                if self.depth == 64 {
                    return bad("the PDF nests too deeply");
                }
                self.depth += 1;
                let nested = match (self.src[self.at], self.src.get(self.at + 1)) {
                    (b'[', _) => self.array().map(Obj::Array),
                    (_, Some(b'<')) => self.dict().map(Obj::Dict),
                    _ => self.hex_string().map(Obj::Str),
                };
                self.depth -= 1;
                nested
            }
            b'0'..=b'9' | b'+' | b'-' | b'.' => self.number(),
            _ => match self.word() {
                b"true" => Ok(Obj::Bool(true)),
                b"false" => Ok(Obj::Bool(false)),
                b"null" => Ok(Obj::Null),
                _ => bad("the PDF contains something unreadable"),
            },
        }
    }

    /// A number, or — if it turns out to be followed by `0 R` — a reference.
    fn number(&mut self) -> Result<Obj> {
        let word = std::str::from_utf8(self.word()).unwrap_or("");
        if let Ok(n) = word.parse::<i64>() {
            let mark = self.at;
            if let (Ok(num), Some(rev)) = (u32::try_from(n), self.reference_tail()) {
                return Ok(Obj::Ref(num, rev));
            }
            self.at = mark;
            return Ok(Obj::Int(n));
        }
        // Real-world files hold a few malformed reals; zero is what readers assume.
        Ok(Obj::Real(word.parse().ok().filter(|n: &f64| n.is_finite()).unwrap_or(0.0)))
    }

    fn reference_tail(&mut self) -> Option<u16> {
        self.skip_space();
        let rev = self.word();
        if rev.is_empty() || !rev.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.skip_space();
        (self.word() == b"R").then(|| std::str::from_utf8(rev).ok()?.parse().ok())?
    }

    fn name(&mut self) -> String {
        self.at += 1; // the slash
        let raw = self.word();
        let mut name = String::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            let escaped = (raw[i] == b'#')
                .then(|| raw.get(i + 1..i + 3))
                .flatten()
                .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
            match escaped {
                Some(byte) => (name.push(byte as char), i += 3),
                None => (name.push(raw[i] as char), i += 1),
            };
        }
        name
    }

    fn string(&mut self) -> Result<Vec<u8>> {
        self.at += 1; // the opening parenthesis
        let (mut out, mut open) = (Vec::new(), 1);
        loop {
            match self.next()? {
                b'(' => (open += 1, out.push(b'(')).1,
                b')' if open == 1 => return Ok(out),
                b')' => (open -= 1, out.push(b')')).1,
                b'\\' => match self.next()? {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'\n' => {}
                    b'\r' => self.at += usize::from(self.peek() == Some(b'\n')),
                    digit @ b'0'..=b'7' => {
                        let mut code = u32::from(digit - b'0');
                        for _ in 0..2 {
                            let Some(d @ b'0'..=b'7') = self.peek() else { break };
                            code = code * 8 + u32::from(d - b'0');
                            self.at += 1;
                        }
                        out.push(code as u8);
                    }
                    other => out.push(other),
                },
                c => out.push(c),
            }
        }
    }

    fn hex_string(&mut self) -> Result<Vec<u8>> {
        self.at += 1; // the opening angle bracket
        let mut digits = Vec::new();
        loop {
            match self.next()? {
                b'>' => break,
                c if is_space(c) => {}
                c => digits.push((c as char).to_digit(16).ok_or(Error("the PDF contains a malformed string"))? as u8),
            }
        }
        Ok(digits.chunks(2).map(|pair| pair[0] << 4 | pair.get(1).copied().unwrap_or(0)).collect())
    }

    fn array(&mut self) -> Result<Vec<Obj>> {
        self.at += 1;
        let mut items = Vec::new();
        while !self.eat(b"]") {
            items.push(self.object()?);
        }
        Ok(items)
    }

    fn dict(&mut self) -> Result<Dict> {
        self.at += 2;
        let mut dict = Dict::default();
        while !self.eat(b">>") {
            if self.peek() != Some(b'/') {
                return bad("the PDF contains a malformed dictionary");
            }
            let key = self.name();
            dict.0.push((key, self.object()?));
        }
        Ok(dict)
    }
}

// ─── 2. Reading ──────────────────────────────────────────────────────────────

/// Where the cross-reference table says an object lives.
#[derive(Clone, Copy)]
enum Slot {
    Free,
    At(usize),
    Packed { pack: u32, index: usize },
}

/// An object stream: many small objects compressed together.
struct Pack {
    data: Vec<u8>,
    offsets: Vec<usize>,
}

pub struct Pdf<'a> {
    src: &'a [u8],
    slots: HashMap<u32, Slot>,
    trailer: Dict,
    /// Offset of the newest cross-reference section; our update points back at it.
    last_xref: usize,
    /// Whether that section is a stream (PDF 1.5+) or a classic table. Ours must match.
    xref_is_stream: bool,
    packs: RefCell<HashMap<u32, Rc<Pack>>>,
}

pub struct Page {
    id: (u32, u16),
    dict: Dict,
    /// The visible rectangle `[x0, y0, x1, y1]` in PDF units, origin bottom-left.
    view: [f64; 4],
    /// Clockwise quarter turns applied when the page is displayed: 0, 90, 180, 270.
    rotate: i64,
}

const LETTER: [f64; 4] = [0.0, 0.0, 612.0, 792.0];

impl<'a> Pdf<'a> {
    pub fn open(src: &'a [u8]) -> Result<Self> {
        if !src.starts_with(b"%PDF-") {
            return bad("that file is not a PDF");
        }
        let tail = src.len().saturating_sub(2048);
        let mark = rfind(&src[tail..], b"startxref")
            .map(|i| tail + i)
            .or_else(|| rfind(src, b"startxref"))
            .ok_or(Error("the PDF has no cross-reference table"))?;
        let last_xref = Lexer::new(src, mark + 9).int()?;

        let mut pdf = Pdf { src, slots: HashMap::new(), trailer: Dict::default(), last_xref, xref_is_stream: false, packs: RefCell::default() };

        // Newest section first; older ones only fill in what is still unknown.
        let (mut todo, mut seen) = (vec![last_xref], HashSet::new());
        while let Some(at) = todo.pop() {
            if !seen.insert(at) {
                continue;
            }
            let (dict, is_stream) = pdf.read_xref(at)?;
            todo.extend(dict.int("Prev").map(|at| at as usize));
            todo.extend(dict.int("XRefStm").map(|at| at as usize)); // hybrid files: read before Prev
            if seen.len() == 1 {
                (pdf.trailer, pdf.xref_is_stream) = (dict, is_stream);
            }
        }

        if !matches!(pdf.trailer.get("Encrypt"), None | Some(Obj::Null)) {
            return bad("that PDF is password-protected; remove the protection and try again");
        }
        Ok(pdf)
    }

    fn read_xref(&mut self, at: usize) -> Result<(Dict, bool)> {
        let mut lexer = Lexer::new(self.src, at);
        if lexer.eat(b"xref") {
            while !lexer.eat(b"trailer") {
                let (first, count) = (lexer.int()?, lexer.int()?);
                for number in first..first.saturating_add(count) {
                    let (offset, _rev) = (lexer.int()?, lexer.int()?);
                    lexer.skip_space();
                    let slot = match lexer.word() {
                        b"n" if offset > 0 => Slot::At(offset),
                        b"n" | b"f" => Slot::Free,
                        _ => return bad("the PDF has a damaged cross-reference table"),
                    };
                    self.slots.entry(number as u32).or_insert(slot);
                }
            }
            return match lexer.object()? {
                Obj::Dict(trailer) => Ok((trailer, false)),
                _ => bad("the PDF has a damaged trailer"),
            };
        }

        let (dict, data) = self.stream_at(at)?;
        let ints = |key: &str| match dict.get(key) {
            Some(Obj::Array(items)) => items.iter().map(|n| n.number().map(|n| n as usize)).collect::<Option<Vec<_>>>(),
            _ => None,
        };
        let &[kind_width, a_width, b_width] = ints("W").unwrap_or_default().as_slice() else {
            return bad("the PDF has a damaged cross-reference stream");
        };
        let row_width = kind_width + a_width + b_width;
        if row_width == 0 || a_width > 8 || b_width > 8 || kind_width > 8 {
            return bad("the PDF has a damaged cross-reference stream");
        }
        let index = ints("Index").unwrap_or_else(|| vec![0, dict.int("Size").unwrap_or(0) as usize]);
        let mut rows = data.chunks_exact(row_width);
        for run in index.chunks_exact(2) {
            for (number, row) in (run[0]..run[0].saturating_add(run[1])).zip(&mut rows) {
                let field = |from: usize, width: usize| row[from..from + width].iter().fold(0usize, |n, &b| n << 8 | b as usize);
                let (a, b) = (field(kind_width, a_width), field(kind_width + a_width, b_width));
                let slot = match if kind_width == 0 { 1 } else { field(0, kind_width) } {
                    0 => Slot::Free,
                    1 => Slot::At(a),
                    2 => Slot::Packed { pack: a as u32, index: b },
                    _ => continue,
                };
                self.slots.entry(number as u32).or_insert(slot);
            }
        }
        Ok((dict, true))
    }

    /// Parse `N G obj …` at an offset; if a stream follows, also say where its data starts.
    fn object_at(&self, at: usize) -> Result<(Obj, Option<usize>)> {
        let mut lexer = Lexer::new(self.src, at);
        (lexer.int()?, lexer.int()?);
        if !lexer.eat(b"obj") {
            return bad("the PDF's cross-reference table points at nothing");
        }
        let obj = lexer.object()?;
        let data = lexer.eat(b"stream").then(|| {
            lexer.at += usize::from(lexer.peek() == Some(b'\r'));
            lexer.at += usize::from(lexer.peek() == Some(b'\n'));
            lexer.at
        });
        Ok((obj, data))
    }

    /// The dictionary and decoded contents of the stream object at an offset.
    fn stream_at(&self, at: usize) -> Result<(Dict, Vec<u8>)> {
        let (Obj::Dict(dict), Some(start)) = self.object_at(at)? else {
            return bad("the PDF is missing a stream it needs");
        };
        // /Length may itself be a reference. Follow it only to a plain object,
        // never into an object stream, or a hostile file could send us in circles.
        let declared = match dict.get("Length") {
            Some(&Obj::Int(n)) => Some(n as usize),
            Some(Obj::Ref(num, _)) => match self.slots.get(num) {
                Some(&Slot::At(at)) => self.object_at(at).ok().and_then(|(obj, _)| obj.number()).map(|n| n as usize),
                _ => None,
            },
            _ => None,
        };
        let rest = &self.src[start..];
        let ends_at = |n: usize| rest.get(n..).is_some_and(|after| Lexer::new(after, 0).eat(b"endstream"));
        let length = match declared {
            Some(n) if ends_at(n) => n,
            _ => find(rest, b"endstream").ok_or(Error("the PDF has an unfinished stream"))?,
        };
        let data = decode(&dict, &rest[..length])?;
        Ok((dict, data))
    }

    fn pack(&self, number: u32) -> Result<Rc<Pack>> {
        if let Some(pack) = self.packs.borrow().get(&number) {
            return Ok(pack.clone());
        }
        let Some(&Slot::At(at)) = self.slots.get(&number) else {
            return bad("the PDF is missing an object stream");
        };
        let (dict, data) = self.stream_at(at)?;
        let (count, first) = (dict.int("N").unwrap_or(0), dict.int("First").unwrap_or(0) as usize);
        let mut lexer = Lexer::new(&data, 0);
        let offsets = (0..count).map(|_| Ok((lexer.int()?, first + lexer.int()?).1)).collect::<Result<_>>()?;
        let pack = Rc::new(Pack { data, offsets });
        self.packs.borrow_mut().insert(number, pack.clone());
        Ok(pack)
    }

    /// The object with this number. A stream is represented by its dictionary.
    fn get(&self, number: u32) -> Result<Obj> {
        match self.slots.get(&number) {
            None | Some(Slot::Free) => Ok(Obj::Null),
            Some(&Slot::At(at)) => Ok(self.object_at(at)?.0),
            Some(&Slot::Packed { pack, index }) => {
                let pack = self.pack(pack)?;
                let at = *pack.offsets.get(index).ok_or(Error("the PDF is missing an object"))?;
                Lexer::new(&pack.data, at).object()
            }
        }
    }

    /// Follow references until something that isn't one.
    fn resolve(&self, obj: &Obj) -> Result<Obj> {
        let mut obj = obj.clone();
        for _ in 0..32 {
            match obj {
                Obj::Ref(number, _) => obj = self.get(number)?,
                value => return Ok(value),
            }
        }
        bad("the PDF refers to itself in circles")
    }

    /// Every page, in reading order, with the attributes it inherits from the page tree.
    pub fn pages(&self) -> Result<Vec<Page>> {
        let no_pages = Error("the PDF has no pages");
        let Obj::Dict(catalog) = self.resolve(self.trailer.get("Root").ok_or(Error("the PDF has no catalog"))?)? else {
            return bad("the PDF has no catalog");
        };

        // Depth-first, with an explicit stack: page trees can be arbitrarily lopsided.
        const INHERITED: [&str; 3] = ["MediaBox", "CropBox", "Rotate"];
        let mut todo = vec![(catalog.get("Pages").ok_or(no_pages)?.clone(), [None, None, None])];
        let (mut pages, mut seen) = (Vec::new(), HashSet::new());
        while let Some((node, inherited)) = todo.pop() {
            let Obj::Ref(number, rev) = node else { continue };
            let Obj::Dict(dict) = self.get(number)? else { continue };
            if !seen.insert(number) {
                continue;
            }
            let mut own: [Option<Obj>; 3] = inherited;
            for (slot, key) in own.iter_mut().zip(INHERITED) {
                if let Some(value) = dict.get(key) {
                    *slot = Some(self.resolve(value)?);
                }
            }
            if let Some(kids) = dict.get("Kids") {
                let Obj::Array(kids) = self.resolve(kids)? else { continue };
                todo.extend(kids.into_iter().rev().map(|kid| (kid, own.clone())));
                continue;
            }

            let [media, crop, rotate] = own;
            let media = media.and_then(|b| self.rect(&b)).unwrap_or(LETTER);
            let crop = crop.and_then(|b| self.rect(&b)).unwrap_or(media);
            let both = [crop[0].max(media[0]), crop[1].max(media[1]), crop[2].min(media[2]), crop[3].min(media[3])];
            let view = if both[0] < both[2] && both[1] < both[3] { both } else { media };
            let rotate = rotate.and_then(|r| r.number()).map_or(0, |r| (r as i64).rem_euclid(360));
            pages.push(Page { id: (number, rev), dict, view, rotate });
        }
        if pages.is_empty() { Err(Error("the PDF has no pages")) } else { Ok(pages) }
    }

    fn rect(&self, obj: &Obj) -> Option<[f64; 4]> {
        let Obj::Array(items) = obj else { return None };
        let n: Vec<f64> = items.iter().filter_map(|n| self.resolve(n).ok()?.number()).collect();
        let &[a, b, c, d] = n.as_slice() else { return None };
        Some([a.min(c), b.min(d), a.max(c), b.max(d)])
    }

    /// The page's existing content streams, as the references the page holds.
    fn contents(&self, page: &Page) -> Result<Vec<Obj>> {
        Ok(match page.dict.get("Contents") {
            Some(Obj::Array(items)) => items.clone(),
            Some(stream @ Obj::Ref(..)) => match self.resolve(stream)? {
                Obj::Array(items) => items,
                Obj::Null => vec![],
                _ => vec![stream.clone()],
            },
            _ => vec![],
        })
    }
}

impl Page {
    /// Carry a point of the page *as displayed* — fractions of its width and
    /// height, origin top-left — into PDF user space.
    fn locate(&self, u: f64, v: f64) -> (f64, f64) {
        let [x0, y0, x1, y1] = self.view;
        let (w, h) = (x1 - x0, y1 - y0);
        match self.rotate {
            90 => (x0 + v * w, y0 + u * h),
            180 => (x1 - u * w, y0 + v * h),
            270 => (x1 - v * w, y1 - u * h),
            _ => (x0 + u * w, y1 - v * h),
        }
    }

    /// Content-stream operators that draw a stamp on this page.
    fn draw(&self, stamp: &Stamp, ops: &mut String) {
        let ([x, y, w, h], ink) = (stamp.rect, stamp.ink);
        let place = |ix: f64, iy: f64| self.locate(x + ix / ink.width * w, y + iy / ink.height * h);
        let distance = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
        let origin = place(0.0, 0.0);
        let scale = (distance(origin, place(1.0, 0.0)) * distance(origin, place(0.0, 1.0))).sqrt();
        let _ = writeln!(ops, "q 1 J 1 j {:.3} w {INK_RGB} RG", ink.pen * scale);
        ops.push_str(&ink.trace(place));
        ops.push_str("S Q\n");
    }
}

fn decode(dict: &Dict, raw: &[u8]) -> Result<Vec<u8>> {
    let first = |obj: Option<&Obj>| match obj {
        Some(Obj::Array(items)) => items.first().cloned(),
        other => other.cloned(),
    };
    let data = match first(dict.get("Filter")) {
        None | Some(Obj::Null) => return Ok(raw.to_vec()),
        Some(Obj::Name(name)) if name == "FlateDecode" => inflate(raw)?,
        _ => return bad("the PDF is compressed in a way Paraph cannot read"),
    };
    let Some(Obj::Dict(parms)) = first(dict.get("DecodeParms")) else { return Ok(data) };
    let columns = parms.int("Columns").unwrap_or(1).clamp(1, 1 << 16) as usize;
    let colors = parms.int("Colors").unwrap_or(1).clamp(1, 32) as usize;
    match parms.int("Predictor").unwrap_or(1) {
        1 => Ok(data),
        10..=15 => unfilter_png(&data, columns * colors, colors),
        _ => bad("the PDF is compressed in a way Paraph cannot read"),
    }
}

fn inflate(raw: &[u8]) -> Result<Vec<u8>> {
    use miniz_oxide::inflate::{decompress_to_vec_with_limit as bare, decompress_to_vec_zlib_with_limit as zlib};
    const LIMIT: usize = 128 << 20;
    // Some writers get the zlib wrapper wrong; the deflate stream inside is usually fine.
    zlib(raw, LIMIT)
        .or_else(|_| bare(raw.get(2..).unwrap_or(&[]), LIMIT))
        .map_err(|_| Error("the PDF contains corrupt compressed data"))
}

/// Undo PNG row filters, which cross-reference streams use to compress well.
fn unfilter_png(data: &[u8], row: usize, pixel: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    let mut above = vec![0u8; row];
    for line in data.chunks_exact(row + 1) {
        let mut cur = line[1..].to_vec();
        for i in 0..row {
            let left = if i >= pixel { cur[i - pixel] } else { 0 };
            let (up, up_left) = (above[i], if i >= pixel { above[i - pixel] } else { 0 });
            cur[i] = cur[i].wrapping_add(match line[0] {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => {
                    let (a, b, c) = (i16::from(left), i16::from(up), i16::from(up_left));
                    let p = a + b - c;
                    let (da, db, dc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if da <= db && da <= dc { left } else if db <= dc { up } else { up_left }
                }
                _ => return bad("the PDF contains corrupt compressed data"),
            });
        }
        out.extend_from_slice(&cur);
        above = cur;
    }
    Ok(out)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

// ─── 3. Signing ──────────────────────────────────────────────────────────────

/// One signature on one page. `rect` is `[x, y, width, height]` as fractions of
/// the page as displayed, origin top-left — the same numbers the browser uses.
pub struct Stamp<'a> {
    pub page: usize,
    pub rect: [f64; 4],
    pub ink: &'a Ink,
}

/// How many pages a PDF has — and, by getting that far, proof that we can sign it.
pub fn page_count(pdf: &[u8]) -> Result<usize> {
    Ok(Pdf::open(pdf)?.pages()?.len())
}

/// The original with the stamps applied: `original ++ delta`.
pub fn sign(original: &[u8], stamps: &[Stamp]) -> Result<Vec<u8>> {
    if stamps.is_empty() {
        return Ok(original.to_vec());
    }
    let pdf = Pdf::open(original)?;
    let pages = pdf.pages()?;
    let mut by_page = BTreeMap::<usize, Vec<&Stamp>>::new();
    for stamp in stamps.iter().filter(|s| s.page < pages.len()) {
        by_page.entry(stamp.page).or_default().push(stamp);
    }

    let mut update = Update::begin(&pdf);
    // A page's own content may leave the drawing state scaled, clipped or
    // flipped. Bracketing it with q … Q hands us a clean slate to draw on.
    let save = update.add_stream(b"q\n");
    for (index, stamps) in by_page {
        let page = &pages[index];
        let mut ops = String::from("Q\n");
        stamps.iter().for_each(|stamp| page.draw(stamp, &mut ops));
        let ink = update.add_stream(ops.as_bytes());

        let mut contents = vec![Obj::Ref(save, 0)];
        contents.extend(pdf.contents(page)?);
        contents.push(Obj::Ref(ink, 0));
        let mut dict = page.dict.clone();
        dict.set("Contents", Obj::Array(contents));
        update.put(page.id, &Obj::Dict(dict));
    }
    Ok(update.finish())
}

/// An incremental update under construction.
struct Update<'a> {
    pdf: &'a Pdf<'a>,
    out: Vec<u8>,
    next: u32,
    /// Object number → (generation, offset) of everything written so far.
    written: BTreeMap<u32, (u16, usize)>,
}

impl<'a> Update<'a> {
    fn begin(pdf: &'a Pdf<'a>) -> Self {
        let mut out = Vec::with_capacity(pdf.src.len() + 4096);
        out.extend_from_slice(pdf.src);
        out.push(b'\n');
        let highest = pdf.slots.keys().max().map_or(0, |n| n + 1);
        let next = highest.max(pdf.trailer.int("Size").unwrap_or(0) as u32);
        Update { pdf, out, next, written: BTreeMap::new() }
    }

    fn put(&mut self, (number, rev): (u32, u16), obj: &Obj) {
        self.written.insert(number, (rev, self.out.len()));
        self.out.extend(format!("{number} {rev} obj\n").bytes());
        obj.write(&mut self.out);
        self.out.extend(b"\nendobj\n");
    }

    fn add_stream(&mut self, data: &[u8]) -> u32 {
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(data, 6);
        let (data, filter) = if packed.len() < data.len() { (&packed[..], "/Filter /FlateDecode ") } else { (data, "") };
        self.write_stream(&format!("<<{filter}/Length {}>>", data.len()), data)
    }

    fn write_stream(&mut self, dict: &str, data: &[u8]) -> u32 {
        let number = self.next;
        self.next += 1;
        self.written.insert(number, (0, self.out.len()));
        self.out.extend(format!("{number} 0 obj\n{dict}\nstream\n").bytes());
        self.out.extend_from_slice(data);
        self.out.extend(b"\nendstream\nendobj\n");
        number
    }

    /// Write the cross-reference section and trailer, in the dialect the file already speaks.
    fn finish(mut self) -> Vec<u8> {
        let mut trailer = Dict::default();
        for key in ["Root", "Info", "ID"] {
            if let Some(value) = self.pdf.trailer.get(key) {
                trailer.set(key, value.clone());
            }
        }
        trailer.set("Prev", Obj::Int(self.pdf.last_xref as i64));

        let start = self.out.len();
        if self.pdf.xref_is_stream {
            // The stream lists itself too, so reserve its number before writing rows.
            self.written.insert(self.next, (0, start));
            let rows: Vec<u8> = self
                .written
                .values()
                .flat_map(|&(rev, at)| [&[1u8][..], &(at as u32).to_be_bytes(), &rev.to_be_bytes()].concat())
                .collect();
            trailer.set("Type", Obj::Name("XRef".into()));
            trailer.set("Size", Obj::Int(i64::from(self.next) + 1));
            trailer.set("W", Obj::Array(vec![Obj::Int(1), Obj::Int(4), Obj::Int(2)]));
            trailer.set("Index", Obj::Array(self.runs().into_iter().flat_map(|(first, n)| [Obj::Int(first), Obj::Int(n)]).collect()));
            trailer.set("Length", Obj::Int(rows.len() as i64));
            let mut dict = Vec::new();
            Obj::Dict(trailer).write(&mut dict);
            self.write_stream(&String::from_utf8_lossy(&dict), &rows);
        } else {
            trailer.set("Size", Obj::Int(i64::from(self.next)));
            self.out.extend(b"xref\n");
            let mut entries = self.written.values();
            for (first, count) in self.runs() {
                self.out.extend(format!("{first} {count}\n").bytes());
                for &(rev, at) in entries.by_ref().take(count as usize) {
                    self.out.extend(format!("{at:010} {rev:05} n \n").bytes());
                }
            }
            self.out.extend(b"trailer\n");
            Obj::Dict(trailer).write(&mut self.out);
            self.out.push(b'\n');
        }
        self.out.extend(format!("startxref\n{start}\n%%EOF\n").bytes());
        self.out
    }

    /// The written object numbers as runs of consecutive numbers: `(first, count)`.
    fn runs(&self) -> Vec<(i64, i64)> {
        let mut runs = Vec::<(i64, i64)>::new();
        for &number in self.written.keys() {
            match runs.last_mut() {
                Some((first, count)) if *first + *count == i64::from(number) => *count += 1,
                _ => runs.push((i64::from(number), 1)),
            }
        }
        runs
    }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A small, valid PDF with a classic cross-reference table.
    pub fn classic(pages: usize) -> Vec<u8> {
        let kids: String = (0..pages).map(|i| format!("{} 0 R ", 3 + i * 2)).collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {pages} /MediaBox [0 0 612 792] >>"),
        ];
        for i in 0..pages {
            let text = format!("BT /F1 24 Tf 72 700 Td (Page {}) Tj ET", i + 1);
            objects.push(format!("<< /Type /Page /Parent 2 0 R /Contents {} 0 R /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>", 4 + i * 2));
            objects.push(format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()));
        }
        let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        offsets.iter().for_each(|at| out.extend(format!("{at:010} 00000 n \n").bytes()));
        out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).bytes());
        out
    }

    /// The same document the modern way: objects packed into an object stream,
    /// located by a compressed, PNG-filtered cross-reference stream.
    fn modern() -> Vec<u8> {
        let packed = [
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 400] /Rotate 90 /Contents 4 0 R >>"),
        ];
        let (mut index, mut bodies) = (String::new(), String::new());
        for (number, body) in packed {
            index += &format!("{number} {} ", bodies.len());
            bodies += &format!("{body}\n");
        }
        let pack = miniz_oxide::deflate::compress_to_vec_zlib(format!("{index}{bodies}").as_bytes(), 6);

        let mut out = b"%PDF-1.7\n".to_vec();
        let content = out.len();
        out.extend(b"4 0 obj\n<< /Length 6 0 R >>\nstream\n0 0 50 50 re f\nendstream\nendobj\n");
        let pack_at = out.len();
        out.extend(format!("5 0 obj\n<< /Type /ObjStm /N 3 /First {} /Filter /FlateDecode /Length {} >>\nstream\n", index.len(), pack.len()).bytes());
        out.extend(&pack);
        out.extend(b"\nendstream\nendobj\n");
        let length_at = out.len();
        out.extend(b"6 0 obj\n15\nendobj\n");
        let xref = out.len();

        // Rows of (type, 2-byte field, 1-byte field), each filtered with PNG "Up".
        let rows: [[u8; 4]; 8] = [
            [0, 0, 0, 255],
            [2, 0, 5, 0],
            [2, 0, 5, 1],
            [2, 0, 5, 2],
            [1, (content >> 8) as u8, content as u8, 0],
            [1, (pack_at >> 8) as u8, pack_at as u8, 0],
            [1, (length_at >> 8) as u8, length_at as u8, 0],
            [1, (xref >> 8) as u8, xref as u8, 0],
        ];
        let (mut filtered, mut above) = (Vec::new(), [0u8; 4]);
        for row in rows {
            filtered.push(2);
            filtered.extend((0..4).map(|i| row[i].wrapping_sub(above[i])));
            above = row;
        }
        let table = miniz_oxide::deflate::compress_to_vec_zlib(&filtered, 6);
        out.extend(format!("7 0 obj\n<< /Type /XRef /Size 8 /W [1 2 1] /Root 1 0 R /Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 4 >> /Length {} >>\nstream\n", table.len()).bytes());
        out.extend(&table);
        out.extend(format!("\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").bytes());
        out
    }

    fn scribble() -> Ink {
        Ink::parse("600 200 24;20,150 150,30 300,170 450,40 580,150;300,100").unwrap()
    }

    fn stamp(page: usize, ink: &Ink) -> Stamp<'_> {
        Stamp { page, rect: [0.5, 0.8, 0.3, 0.05], ink }
    }

    #[test]
    fn reads_a_classic_pdf() {
        assert_eq!(page_count(&classic(3)).unwrap(), 3);
    }

    #[test]
    fn reads_a_modern_pdf() {
        let bytes = modern();
        let pdf = Pdf::open(&bytes).unwrap();
        assert!(pdf.xref_is_stream);
        let pages = pdf.pages().unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!((pages[0].view, pages[0].rotate), ([0.0, 0.0, 200.0, 400.0], 90));
    }

    #[test]
    fn refuses_what_is_not_a_pdf() {
        assert!(page_count(b"hello").is_err());
        assert!(page_count(b"%PDF-1.4\nnothing else").is_err());
        assert!(page_count(&classic(1)[..200]).is_err());
    }

    #[test]
    fn signing_nothing_changes_nothing() {
        let original = classic(1);
        assert_eq!(sign(&original, &[]).unwrap(), original);
    }

    #[test]
    fn the_original_is_a_prefix_of_the_signed_copy() {
        for original in [classic(2), modern()] {
            let ink = scribble();
            let signed = sign(&original, &[stamp(0, &ink)]).unwrap();
            assert!(signed.len() > original.len());
            assert_eq!(&signed[..original.len()], &original[..]);
        }
    }

    #[test]
    fn a_signed_copy_is_still_a_readable_pdf() {
        for original in [classic(2), modern()] {
            let ink = scribble();
            let signed = sign(&original, &[stamp(0, &ink), stamp(0, &ink), stamp(9, &ink)]).unwrap();
            let pdf = Pdf::open(&signed).unwrap();
            let pages = pdf.pages().unwrap();
            assert_eq!(pages.len(), page_count(&original).unwrap());

            // The page now reads: save state, original content, restore + ink.
            let contents = pdf.contents(&pages[0]).unwrap();
            assert_eq!(contents.len(), 3);
            let Some(&Slot::At(at)) = (match contents[2] {
                Obj::Ref(number, _) => pdf.slots.get(&number),
                _ => None,
            }) else {
                panic!("the ink stream should be a plain object")
            };
            let ink_ops = String::from_utf8(pdf.stream_at(at).unwrap().1).unwrap();
            assert!(ink_ops.starts_with("Q\nq 1 J 1 j "));
            assert_eq!(ink_ops.matches("S Q\n").count(), 2);

            // And signing the signed copy works too: the chain of updates holds.
            let twice = sign(&signed, &[stamp(0, &ink)]).unwrap();
            assert_eq!(Pdf::open(&twice).unwrap().pages().unwrap().len(), pages.len());
        }
    }

    #[test]
    fn stamps_land_where_the_reader_sees_them() {
        let page = |rotate| Page { id: (1, 0), dict: Dict::default(), view: [10.0, 20.0, 210.0, 420.0], rotate };
        // The displayed top-left corner, for each rotation.
        assert_eq!(page(0).locate(0.0, 0.0), (10.0, 420.0));
        assert_eq!(page(90).locate(0.0, 0.0), (10.0, 20.0));
        assert_eq!(page(180).locate(0.0, 0.0), (210.0, 20.0));
        assert_eq!(page(270).locate(0.0, 0.0), (210.0, 420.0));
        // Moving right on screen.
        assert_eq!(page(0).locate(1.0, 0.0), (210.0, 420.0));
        assert_eq!(page(90).locate(1.0, 0.0), (10.0, 420.0));
    }

    #[test]
    fn objects_survive_a_round_trip() {
        let source = b"<< /Type /Page /A#20B [1 -2.5 (par(en)s\\051) <48 49> true null 12 0 R] /Nested << /K /V >> >>";
        let parsed = Lexer::new(source, 0).object().unwrap();
        let mut written = Vec::new();
        parsed.write(&mut written);
        assert_eq!(Lexer::new(&written, 0).object().unwrap(), parsed);
        let Obj::Dict(dict) = parsed else { panic!() };
        assert_eq!(dict.get("A B"), Some(&Obj::Array(vec![
            Obj::Int(1), Obj::Real(-2.5), Obj::Str(b"par(en)s)".to_vec()), Obj::Str(b"HI".to_vec()),
            Obj::Bool(true), Obj::Null, Obj::Ref(12, 0),
        ])));
    }
}
