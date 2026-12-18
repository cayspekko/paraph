//! Ink: a signature as the pen strokes that made it.
//!
//! A signature is never an image here. It is a list of strokes, each a list of
//! points, kept as plain text:
//!
//! ```text
//! W H PEN;x,y x,y x,y;x,y x,y
//! ```
//!
//! `W H` is the size of the box the strokes live in, `PEN` the nib width, all
//! in the same integer units. Strokes are separated by `;`, points by a space.
//! It is small, crisp at any zoom, and readable by a human with a text editor.
//!
//! The browser draws ink as SVG (`assets/ink.js`); this module draws the same
//! curve as PDF path operators. The two must agree: a stroke runs from its
//! first point to its last, curving through the midpoints in between.

pub struct Ink {
    pub width: f64,
    pub height: f64,
    pub pen: f64,
    strokes: Vec<Vec<(f64, f64)>>,
}

const MAX_TEXT: usize = 256 * 1024;
const MAX_EXTENT: f64 = 100_000.0;

impl Ink {
    pub fn parse(text: &str) -> Option<Ink> {
        if text.len() > MAX_TEXT {
            return None;
        }
        let mut parts = text.split(';');
        let mut head = parts.next()?.split(' ').map(|n| n.parse::<u32>().ok().map(f64::from));
        let (width, height, pen) = (head.next()??, head.next()??, head.next()??);
        let sane = |v: f64| (1.0..=MAX_EXTENT).contains(&v);
        if head.next().is_some() || !sane(width) || !sane(height) || !sane(pen) {
            return None;
        }

        let point = |p: &str| {
            let (x, y) = p.split_once(',')?;
            let (x, y) = (f64::from(x.parse::<u32>().ok()?), f64::from(y.parse::<u32>().ok()?));
            (x <= width && y <= height).then_some((x, y))
        };
        let strokes = parts
            .map(|stroke| stroke.split(' ').map(point).collect::<Option<Vec<_>>>())
            .collect::<Option<Vec<_>>>()?;
        (!strokes.is_empty()).then_some(Ink { width, height, pen, strokes })
    }

    /// The strokes as a PDF path, each point carried onto the page by `place`.
    pub fn trace(&self, place: impl Fn(f64, f64) -> (f64, f64)) -> String {
        use std::fmt::Write;
        let mut path = String::new();
        let mut put = |points: &[(f64, f64)], op: &str| {
            for &(x, y) in points {
                let (x, y) = place(x, y);
                let _ = write!(path, "{x:.2} {y:.2} ");
            }
            path.push_str(op);
            path.push('\n');
        };

        for stroke in &self.strokes {
            let (first, last) = (stroke[0], stroke[stroke.len() - 1]);
            put(&[first], "m");
            let mut pen = first;
            for pair in stroke.windows(2).skip(1) {
                // A quadratic curve bending at pair[0], ending halfway to pair[1].
                // PDF only speaks cubics, so raise its degree.
                let (bend, end) = (pair[0], mid(pair[0], pair[1]));
                put(&[toward(pen, bend), toward(end, bend), end], "c");
                pen = end;
            }
            put(&[last], "l"); // for a lone point this is a dot, thanks to round caps
        }
        path
    }
}

fn mid(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

/// Two thirds of the way from `from` to `to`.
fn toward(from: (f64, f64), to: (f64, f64)) -> (f64, f64) {
    (from.0 + (to.0 - from.0) * 2.0 / 3.0, from.1 + (to.1 - from.1) * 2.0 / 3.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_what_the_pad_writes() {
        let ink = Ink::parse("600 200 26;10,20 30,40 50,60;100,100").unwrap();
        assert_eq!((ink.width, ink.height, ink.pen), (600.0, 200.0, 26.0));
        assert_eq!(ink.strokes.len(), 2);
        assert_eq!(ink.strokes[1], vec![(100.0, 100.0)]);
    }

    #[test]
    fn refuses_anything_else() {
        for bad in ["", "600 200 26", "600 200;1,1", "0 200 26;1,1", "600 200 26;1", "600 200 26;700,1", "600 200 26;1,1;", "6e2 200 26;1,1", "600 200 26;-1,1"] {
            assert!(Ink::parse(bad).is_none(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn traces_a_path() {
        let ink = Ink::parse("100 100 10;0,0 50,0 100,100;7,7").unwrap();
        let path = ink.trace(|x, y| (x, 100.0 - y));
        let ops: String = path.lines().map(|l| l.chars().last().unwrap()).collect();
        assert_eq!(ops, "mclml");
        assert!(path.starts_with("0.00 100.00 m\n"));
        assert!(path.contains("100.00 0.00 l\n"));
    }
}
