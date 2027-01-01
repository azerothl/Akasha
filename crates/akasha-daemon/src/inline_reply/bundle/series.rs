//! Declarative, data-bound series for the compact SVG writer.
//! A series can choose its axes and scale, never override an individual
//! point or caption. The common vector renderer handles the XML boundary.
use super::{super::vector, consistency};
use std::fmt::Write;

pub(super) const GUIDE: &str = "Le moteur dessine le SVG depuis la table finale. Prépare à sa place un bloc plot d'une seule ligne, sans XML ni points individuels. Syntaxe exacte (chaque paramètre numérique en pixels) :
largeur hauteur type colonneLibellé colonneValeur scale=N start=N step=N size=N
Type hbar ou vbar pour les barres horizontales ou verticales, hdot ou vdot pour les points. Colonnes par lettres CSV ou clés JSON. scale multiplie chaque valeur, start est la première position transversale, step l'écart entre deux positions successives et size l'épaisseur. Pour un dessin indépendant ou non représentable seulement, remplace plot par un bloc svg autonome.";

// Only a single series declaration can fill a plot slot. Convert the
// compact header to the same checked layout used by two-line drawings.
// In particular no labels or measurements can be supplied in the plan.
pub(super) fn plan(tag: &str, data: &str, body: &str, spec: &str) -> Option<String> {
    if body.len() > 1024 {
        return None;
    }
    let mut fields = body.split_whitespace().peekable();
    if fields.peek() == Some(&"svg") {
        fields.next();
    }
    let (w, h) = (number(fields.next()?)?, number(fields.next()?)?);
    if fields.peek() == Some(&"plot") {
        fields.next();
    }
    let description = fields.collect::<Vec<_>>().join(" ");
    project(tag, data, &format!("svg {w} {h}\nplot {description}"), spec)
}

pub(super) fn declared(body: &str) -> bool {
    body.lines()
        .any(|line| line.split_whitespace().next() == Some("plot"))
}

struct Layout<'a> {
    horizontal: bool,
    dot: bool,
    label: &'a str,
    value: &'a str,
    scale: u32,
    placement: Placement,
    size: u32,
    origin: u32,
    color: &'a str,
}

enum Placement {
    Regular { start: u32, step: u32 },
    Explicit(Vec<u32>),
}

impl Placement {
    fn positions(&self, n: usize, separation: u32) -> Option<Vec<u32>> {
        let coords = match self {
            Self::Regular { start, step } => {
                (0..n as u32).map(|i| start + step * i).collect::<Vec<_>>()
            }
            Self::Explicit(values) => {
                if values.len() != n {
                    return None;
                }
                values.clone()
            }
        };
        coords
            .windows(2)
            .all(|pair| pair[1] >= pair[0] + separation)
            .then_some(coords)
    }
}

fn number(s: &str) -> Option<u32> {
    s.parse().ok().filter(|x| *x <= 8192)
}

impl<'a> Layout<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let mut words = line.split_whitespace();
        if words.next()? != "plot" {
            return None;
        }
        let (horizontal, dot) = match words.next()? {
            "hbar" => (true, false),
            "vbar" => (false, false),
            "hdot" => (true, true),
            "vdot" => (false, true),
            _ => return None,
        };
        let label = words.next()?;
        let value = words.next()?;
        if label == value {
            return None;
        }
        let mut fields = std::collections::BTreeMap::new();
        for token in words {
            let (field, s) = token.split_once('=')?;
            if fields.insert(field, s).is_some() {
                return None;
            }
        }
        let scale = number(fields.remove("scale")?)?;
        let size = number(fields.remove("size")?)?;
        let placement = if let Some(value) = fields.remove("positions") {
            Placement::Explicit(value.split(',').map(number).collect::<Option<Vec<_>>>()?)
        } else {
            let start = number(fields.remove("start")?)?;
            let step = number(fields.remove("step")?)?;
            if step < size {
                return None;
            }
            Placement::Regular { start, step }
        };
        let origin = number(fields.remove("origin").unwrap_or("8"))?;
        let color = vector::paint(fields.remove("color").unwrap_or("#285888"))?;
        if !fields.is_empty()
            || size == 0
            || scale == 0
            || color.eq_ignore_ascii_case("none")
            || color.eq_ignore_ascii_case("transparent")
        {
            return None;
        }
        Some(Self {
            horizontal,
            dot,
            label,
            value,
            scale,
            placement,
            size,
            origin,
            color,
        })
    }

    fn points(&self, tag: &str, body: &str) -> Option<Vec<(String, u32)>> {
        // CSV identifiers with leading zeroes can be labels but never metrics.
        if tag.eq_ignore_ascii_case("csv") {
            let (header, rows) = consistency::table(body)?;
            let index = |field: &str| {
                let mut matching = header.iter().enumerate().filter(|(_, key)| *key == field);
                let named = matching.next().map(|(i, _)| i);
                let position = ('A'..='Z').position(|c| field == c.to_string());
                if matching.next().is_some() || matches!((named,position),(Some(a),Some(b)) if a!=b)
                {
                    return None;
                }
                named.or(position)
            };
            let (a, b) = (index(self.label)?, index(self.value)?);
            if a == b {
                return None;
            }
            return rows
                .iter()
                .map(|row| {
                    let s = row.get(b)?.trim();
                    let n = number(s)?;
                    (n.to_string() == s).then(|| (row[a].to_string(), n))
                })
                .collect();
        }
        if !tag.eq_ignore_ascii_case("json") {
            return None;
        }
        let data = crate::orchestration_acceptance::parse_strict_json(body.as_bytes()).ok()?;
        data.as_array()?
            .iter()
            .map(|row| {
                let item = row.as_object()?;
                Some((
                    item.get(self.label)?.as_str()?.to_owned(),
                    u32::try_from(item.get(self.value)?.as_u64()?).ok()?,
                ))
            })
            .collect()
    }
}

// Never splice an element fragment into another drawing. A malformed
// declaration or an out-of-bounds point rejects the whole projection.
#[cfg(test)]
fn render(tag: &str, data: &str, body: &str) -> Option<String> {
    project(tag, data, body, "")
}

pub(super) fn project(tag: &str, data: &str, body: &str, spec: &str) -> Option<String> {
    if data.len() > 16384 || body.len() > 1024 {
        return None;
    }
    let mut lines = body.lines().filter(|s| !s.trim().is_empty());
    let mut canvas = lines.next()?.split_whitespace();
    if canvas.next()? != "svg" {
        return None;
    }
    let (w, h) = (number(canvas.next()?)?, number(canvas.next()?)?);
    let series = Layout::parse(lines.next()?)?;
    // Explicit, unquoted assignments are constraints, even if the
    // declaration is provided on the legacy fenced path or during repair.
    static ATTR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(scale|size|origin)\s*=\s*([0-9]+)\b").unwrap()
    });
    let plain = super::super::QUOTED.replace_all(spec, " ");
    for field in ATTR.captures_iter(&plain) {
        let end = field.get(2)?.end();
        if plain[end..]
            .strip_prefix(['.', ','])
            .is_some_and(|tail| tail.starts_with(|c: char| c.is_ascii_digit()))
        {
            continue;
        }
        let actual = match field[1].to_ascii_lowercase().as_str() {
            "scale" => series.scale,
            "size" => series.size,
            "origin" => series.origin,
            _ => return None,
        };
        if number(&field[2])? != actual {
            return None;
        }
    }
    if vector::canvas(spec).is_some_and(|dims| dims != (w, h)) {
        return None;
    }
    if canvas.next().is_some() || lines.next().is_some() {
        return None;
    }
    let rows = series.points(tag, data)?;
    if rows.is_empty() || rows.len() > 64 {
        return None;
    }
    let (along, across) = if series.horizontal { (w, h) } else { (h, w) };
    let mut out = format!("svg {w} {h}\n");
    let size = series.size;
    let color = series.color;
    let origin = series.origin;
    let mut previous_right = 0.;
    let separation = if series.horizontal {
        size.max(18)
    } else {
        size
    };
    let positions = series.placement.positions(rows.len(), separation)?;
    for (pos, (label, value)) in positions.into_iter().zip(rows) {
        let label = label.trim();
        if label.is_empty()
            || label.len() > 96
            || label.contains(vector::CALC)
            || label
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{0060}'))
        {
            return None;
        }
        let caption = format!("{label} {value}");
        let span = vector::label_width(&caption).ceil() + 4.;
        let length = value.checked_mul(series.scale)?;
        let end = origin.checked_add(length)?;
        if end > along || pos + size > across {
            return None;
        }
        let mid = f64::from(pos) + f64::from(size) / 2.;
        let radius = if series.dot { f64::from(size) / 2. } else { 0. };
        if series.dot {
            if f64::from(end) < radius || f64::from(end) + radius > f64::from(along) {
                return None;
            }
            let (cx, cy) = if series.horizontal {
                (f64::from(end), mid)
            } else {
                (mid, f64::from(h - end))
            };
            writeln!(out, "circle {cx} {cy} {radius} {color}").ok()?;
        } else if series.horizontal {
            writeln!(out, "rect {origin} {pos} {length} {size} {color}").ok()?;
        } else {
            writeln!(out, "rect {pos} {} {size} {length} {color}", h - end).ok()?;
        }
        // Keep text after an explicit paint token, so a label cannot be
        // parsed as a style attribute. Do not truncate or rescale data.
        let (x, y, anchor) = if series.horizontal {
            let x = f64::from(end) + radius + 6.;
            if x + span > f64::from(w) {
                return None;
            }
            (x, mid + 5., "start")
        } else {
            if mid - span / 2. < previous_right || mid + span / 2. > f64::from(w) {
                return None;
            }
            previous_right = mid + span / 2.;
            (mid, f64::from(h - end) - radius - 6., "middle")
        };
        if y < 14. || y + 4. > f64::from(h) {
            return None;
        }
        writeln!(out, "text {x} {y} {anchor} fill=#161b24 {caption}").ok()?;
    }
    if out.len() > 16384 {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    const CSV: &str = "seuil,article,mesure\n10,Neige,31\n2,Argile,14";
    const CHART: &str = "svg 560 150\nplot hbar B C scale=7 start=26 step=48 size=22 color=navy";

    #[test]
    fn data_owns_order_units_and_geometry() {
        let drawing = render("csv", CSV, CHART).unwrap();
        let xml = vector::expand(&drawing).unwrap();
        assert!(xml.contains(r#"<rect x="8" y="26" width="217" height="22" fill="navy"/>"#));
        assert!(xml.contains(r#"<rect x="8" y="74" width="98" height="22" fill="navy"/>"#));
        assert!(xml.contains(">Neige 31</text>") && xml.contains(">Argile 14</text>"));
        let named = CHART.replace("B C", "article mesure");
        assert_eq!(render("csv", CSV, &named).unwrap(), drawing);
        let updated = render("csv", &CSV.replace(",31", ",18"), &named).unwrap();
        assert!(updated.contains("rect 8 26 126 22") && updated.contains("Neige 18"));
        assert!(!updated.contains("217"));
    }

    #[test]
    fn object_rows_and_point_marks_use_the_same_source() {
        let json = r#"[{"lieu":"<S&N>","taux":8},{"lieu":"Plaine","taux":12}]"#;
        for kind in ["vbar", "vdot", "hdot", "hbar"] {
            let spec = format!(
                "svg 600 400\nplot {kind} lieu taux scale=3 start=80 size=8 step=120 origin=11"
            );
            let xml = vector::expand(&render("json", json, &spec).unwrap()).unwrap();
            assert!(xml.contains("&lt;S&amp;N&gt; 8</text>") && xml.contains(">Plaine 12</text>"));
            assert_eq!(xml.matches("<text ").count(), 2);
            if kind == "vdot" {
                assert!(xml.contains(r#"cx="204" cy="353" r="4""#));
            }
            if kind == "vbar" {
                assert!(xml.contains(r#"y="353" width="8" height="36""#));
            }
            assert!(render("json", &json.replace(":8", ":4294967295"), &spec).is_none());
        }
    }

    #[test]
    fn explicit_chart_constraints_are_checked_before_projection() {
        assert!(project("csv", CSV, CHART, "scale=7").is_some());
        assert!(project("csv", CSV, CHART, "scale=9").is_none());
        assert!(project("csv", CSV, CHART, "origine « scale=9 »").is_some());
        assert!(project("csv", CSV, CHART, "scale=7, size=1").is_none());
    }

    #[test]
    fn series_fail_atomically_on_unclear_or_unsafe_bindings() {
        for data in [
            CSV.replace(",14", ",014"),
            CSV.replace("Argile", "\"Rive\nrect\""),
            CSV.replace(",14", ",1.25"),
            CSV.replace(",31", ",9000"),
            CSV.replace(",31", ",300"),
            CSV.replace("seuil,article", "B,article"),
            CSV.replace("Argile", "@{A9}"),
        ] {
            assert!(render("csv", &data, CHART).is_none(), "{data}");
        }
        for spec in [
            CHART.replace("B C", "A A"),
            CHART.replace("B C", "B absent"),
            CHART.replace("scale=7", "scale=7 scale=10"),
            CHART.replace("scale=7", "scale=0"),
            CHART.replace("navy", "url(#a)"),
            CHART.replace("start=26", "start=500"),
            format!("{CHART}\ntext 1 1 start autre"),
        ] {
            assert!(render("csv", CSV, &spec).is_none(), "{spec}");
        }
    }
}
