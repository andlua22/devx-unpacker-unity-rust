//! Ordered JSON scenario diffs and RGBA pixel diffs. IDs stay exact, including 64-bit PathIDs.
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};
#[derive(Debug, Default, Serialize)]
pub struct Difference {
    pub changed: usize,
    pub samples: Vec<String>,
    pub max_error: f64,
}
impl Difference {
    fn record(&mut self, path: String, delta: f64) {
        self.changed += 1;
        self.max_error = self.max_error.max(delta);
        if self.samples.len() < 32 {
            self.samples.push(path)
        }
    }
    fn visit(&mut self, path: &str, a: &Value, b: &Value, tolerance: f64) {
        match (a, b) {
            (Value::Array(x), Value::Array(y)) => {
                for i in 0..x.len().max(y.len()) {
                    let p = format!("{path}/{i}");
                    if let (Some(l), Some(r)) = (x.get(i), y.get(i)) {
                        self.visit(&p, l, r, tolerance)
                    } else {
                        self.record(p, 0.)
                    }
                }
            }
            (Value::Object(x), Value::Object(y)) => {
                for k in x.keys().chain(y.keys()).collect::<BTreeSet<_>>() {
                    let key = k.replace('~', "~0").replace('/', "~1");
                    let p = format!("{path}/{key}");
                    if let (Some(l), Some(r)) = (x.get(k), y.get(k)) {
                        self.visit(&p, l, r, tolerance)
                    } else {
                        self.record(p, 0.)
                    }
                }
            }
            (Value::Number(x), Value::Number(y)) if x != y => {
                // Converting a 64-bit ID to f64 before comparing can erase the low bits.
                let integer = x.as_i128().zip(y.as_i128());
                let identity = matches!(
                    path.rsplit('/').next(),
                    Some("path_id" | "m_PathID" | "file_index" | "m_FileID")
                );
                if identity || integer.is_some() {
                    let delta = integer.map_or(0., |(l, r)| l.abs_diff(r) as f64);
                    self.record(path.into(), delta);
                    return;
                }
                let delta = (x.as_f64().unwrap() - y.as_f64().unwrap()).abs();
                if delta > tolerance {
                    self.record(path.into(), delta)
                }
            }
            _ if a != b => self.record(path.into(), 0.),
            _ => {}
        }
    }
}
pub fn compare(a: &Path, b: &Path, tolerance: f64) -> Result<Difference, String> {
    if !tolerance.is_finite() || tolerance < 0. {
        return Err("tolerance must be nonnegative and finite".into());
    }
    let mut d = Difference::default();
    if a.extension().is_some_and(|e| e == "json") {
        d.visit("", &super::json(a)?, &super::json(b)?, tolerance)
    } else {
        let load = |path: &Path| {
            image::open(path)
                .map(|i| i.into_rgba8())
                .map_err(|e| format!("{}: {e}", path.display()))
        };
        let x = load(a)?;
        let y = load(b)?;
        if x.dimensions() != y.dimensions() {
            return Err(format!(
                "image dimensions differ {:?} vs {:?}",
                x.dimensions(),
                y.dimensions()
            ));
        }
        for (i, j, p) in x.enumerate_pixels() {
            let other = y.get_pixel(i, j);
            let delta = (0..4).map(|k| p[k].abs_diff(other[k])).max().unwrap() as f64;
            if delta > tolerance {
                d.record(format!("{i},{j}"), delta)
            }
        }
    }
    Ok(d)
}
