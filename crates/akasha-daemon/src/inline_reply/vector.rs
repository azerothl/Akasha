//! A compact spelling of SVG primitives. Only the author chooses the
//! geometry, paint, text and drawing order. Never repair a partial drawing.
use regex::Regex;
use std::{fmt::Write, sync::LazyLock};

pub(super) const GUIDE: &str =
    "Pour le bloc svg, fournis les primitives en texte brut sans XML. Le moteur produit les balises. Première ligne obligatoire : svg largeur hauteur. Puis une ligne par forme, dans l’ordre de dessin :
rect x y largeur hauteur couleur
circle cx cy rayon couleur
ellipse cx cy rx ry couleur
line x1 y1 x2 y2 couleur
text x=X y=Y ancrage texte libre
Remplace chaque coordonnée et dimension par un nombre. Pour chaque texte donne les DEUX coordonnées x et y puis un seul ancrage (start, middle ou end). Couleur #hex ou nom CSS. Texte noir par défaut, couleur facultative via fill=couleur après l’ancrage. Réserve le XML direct aux éléments non représentables.";

const MAX_BYTES: usize = 16 * 1024;
const MAX_ELEMENTS: usize = 128;

pub(super) const CALC: &str = "@{";

pub(super) fn primitive_rows(body: &str) -> bool {
    matches!(
        body.split_whitespace().next(),
        Some("rect" | "line" | "circle" | "ellipse" | "text")
    )
}

// A compact drawing may omit its first row. Only a literal pair of
// root attributes at the start of this block's own specification can
// supply it. Never infer the canvas from primitive sizes or viewBox.
pub(super) fn restore_canvas(spec: &str, body: &str) -> Option<String> {
    if body.len() > MAX_BYTES || !primitive_rows(body) {
        return None;
    }
    let (width, height) = canvas(spec)?;
    let drawing = format!("svg {width} {height}\n{body}");
    // Validate the entire candidate (including limits) before using it.
    expand(&drawing)?;
    Some(drawing)
}

pub(super) fn canvas(spec: &str) -> Option<(u32, u32)> {
    static ROOT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^\s*[1-9][0-9]*[.)]\s+(?:bloc|block)\s+svg\b[\s:—–-]*",
            r"(?:(?:image|svg|autonome|standalone|canvas|toile|avec|with)\s+)*",
            r#"(?:xmlns\s*=\s*"http://www\.w3\.org/2000/svg"\s*,?\s*)?"#,
            r#"(width|height)\s*=\s*"([1-9][0-9]{0,3})"(?:\s*,\s*|\s+(?:(?:et|and)\s+)?)"#,
            r#"(width|height)\s*=\s*"([1-9][0-9]{0,3})"\s*(?:[,.;]|$)"#
        ))
        .unwrap()
    });
    static DIMENSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:width|height)\b").unwrap());
    let attrs = ROOT.captures(spec)?;
    if attrs[1].eq_ignore_ascii_case(&attrs[3]) || DIMENSION.find_iter(spec).count() != 2 {
        return None;
    }
    let (width, height) = if attrs[1].eq_ignore_ascii_case("width") {
        (&attrs[2], &attrs[4])
    } else {
        (&attrs[4], &attrs[2])
    };
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn attributes(tag: &str) -> Option<&'static [&'static str]> {
    Some(match tag {
        "rect" => &["x", "y", "width", "height"],
        "circle" => &["cx", "cy", "r"],
        "ellipse" => &["cx", "cy", "rx", "ry"],
        "line" => &["x1", "y1", "x2", "y2"],
        "text" => &["x", "y"],
        _ => return None,
    })
}

// Validate the positions of all markers before substitution. Only an
// entire numeric slot or ordinary caption text may refer to a cell. In
// particular, the drawing language and its paint tokens are never templates.
// The resolved drawing still passes expand(), including geometry bounds.
pub(super) fn formula_slots(body: &str) -> Option<()> {
    if body.len() > MAX_BYTES || !(is_compact(body) || primitive_rows(body)) {
        return None;
    }
    for line in body.lines().filter(|line| line.contains(CALC)) {
        let mut row = line.trim_start_matches([' ', '\t']);
        let tag = field(&mut row)?;
        for attr in attributes(tag)? {
            let token = value(&mut row, attr)?;
            if token.contains(CALC) {
                let expr = token.strip_prefix(CALC)?.strip_suffix('}')?;
                if expr.contains(['{', '}']) {
                    return None;
                }
            }
        }
        if tag == "text" {
            // Validate and consume the anchor and optional paint, leaving
            // the caption, whose markers follow ordinary prose boundaries.
            text_style(&mut row)?;
        } else if row.contains(CALC) {
            return None;
        }
    }
    Some(())
}

// A string from another block can be placed in a caption only after
// coordinates, anchor and optional paint. Never interpret it as syntax.
pub(super) fn caption_slot(prefix: &str) -> bool {
    let mut row = prefix.trim_start_matches([' ', '\t']);
    field(&mut row) == Some("text")
        && value(&mut row, "x").is_some()
        && value(&mut row, "y").is_some()
        && text_style(&mut row).is_some()
        && !row.ends_with("fill=")
}

// Keep the remainder intact for text, including repeated spaces and units.
fn field<'a>(row: &mut &'a str) -> Option<&'a str> {
    let (value, rest) = row.split_at(row.find([' ', '\t']).unwrap_or(row.len()));
    *row = rest.trim_start_matches([' ', '\t']);
    (!value.is_empty()).then_some(value)
}

// Coordinates can be positional or labelled. Keep the order fixed and
// require the expected name so swapping, omitting or duplicating a field
// cannot silently move an element.
fn value<'a>(row: &mut &'a str, attr: &str) -> Option<&'a str> {
    let token = field(row)?;
    let named = |name: &str| {
        name == attr
            || matches!(
                (name, attr),
                ("w" | "largeur", "width")
                    | ("h" | "hauteur", "height")
                    | ("rayon", "r")
                    | ("couleur", "fill" | "stroke")
                    | ("anchor" | "ancrage", "text-anchor")
            )
    };
    if named(token) {
        field(row)
    } else if let Some((name, val)) = token.split_once('=') {
        (named(name) && !val.is_empty()).then_some(val)
    } else {
        Some(token)
    }
}

// Validate the unitless decimal but serialize the original spelling.
fn number<'a>(row: &mut &'a str, attr: &str, min: f64, max: f64) -> Option<&'a str> {
    let s = value(row, attr)?;
    if s.len() > 16
        || !s
            .strip_prefix('-')
            .unwrap_or(s)
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.')
    {
        return None;
    }
    (min..=max).contains(&s.parse::<f64>().ok()?).then_some(s)
}

// Accept literal paint values only. No CSS functions, references or globals.
pub(super) fn paint(value: &str) -> Option<&str> {
    const NAMES: &str = "
        aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond
        blue blueviolet brown burlywood cadetblue chartreuse chocolate coral cornflowerblue
        cornsilk crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgreen darkgrey
        darkkhaki darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon
        darkseagreen darkslateblue darkslategray darkslategrey darkturquoise darkviolet
        deeppink deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen
        fuchsia gainsboro ghostwhite gold goldenrod gray green greenyellow grey honeydew
        hotpink indianred indigo ivory khaki lavender lavenderblush lawngreen lemonchiffon
        lightblue lightcoral lightcyan lightgoldenrodyellow lightgray lightgreen lightgrey
        lightpink lightsalmon lightseagreen lightskyblue lightslategray lightslategrey
        lightsteelblue lightyellow lime limegreen linen magenta maroon mediumaquamarine
        mediumblue mediumorchid mediumpurple mediumseagreen mediumslateblue mediumspringgreen
        mediumturquoise mediumvioletred midnightblue mintcream mistyrose moccasin navajowhite
        navy none oldlace olive olivedrab orange orangered orchid palegoldenrod palegreen
        paleturquoise palevioletred papayawhip peachpuff peru pink plum powderblue purple
        rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown seagreen seashell
        sienna silver skyblue slateblue slategray slategrey snow springgreen steelblue tan
        teal thistle tomato transparent turquoise violet wheat white whitesmoke yellow yellowgreen";
    let valid = match value.strip_prefix('#') {
        Some(hex) => {
            matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
        }
        None => NAMES
            .split_ascii_whitespace()
            .any(|name| name.eq_ignore_ascii_case(value)),
    };
    valid.then_some(value)
}

// Compact drawings have no font metrics. For default black lettering,
// estimate a horizontal footprint in ems at the SVG default font size.
// An explicitly painted label is left alone. Where a preceding dark
// shape obscures the label, look for the closest clear space on the
// same baseline. Neither the primitive dimensions nor the data change.
#[derive(Clone, Copy)]
struct Bounds {
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
}

impl Bounds {
    fn shape(tag: &str, values: [f64; 4], color: &str) -> Option<Self> {
        // Only handle opaque fills that are unambiguously dark.
        let dark = match color.strip_prefix('#') {
            Some(rgb) if rgb.len() == 6 => rgb.as_bytes().chunks_exact(2).all(|c| c[0] <= b'4'),
            Some(rgb) if rgb.len() == 3 => rgb.bytes().all(|c| c <= b'4'),
            _ => color.eq_ignore_ascii_case("black"),
        };
        if !dark {
            return None;
        }
        let [x, y, a, b] = values;
        let (left, top, right, bottom) = match tag {
            "rect" => (x, y, x + a, y + b),
            "circle" => (x - a, y - a, x + a, y + a),
            "ellipse" => (x - a, y - b, x + a, y + b),
            _ => return None,
        };
        (left < right && top < bottom).then_some(Self {
            left,
            top,
            right,
            bottom,
        })
    }
}

fn contrast(
    out: &mut String,
    canvas: f64,
    shapes: &[Bounds],
    x: f64,
    y: f64,
    anchor: &str,
    label: &str,
) {
    if shapes.is_empty() {
        return;
    }
    const EM: f64 = 16.;
    const GAP: f64 = EM / 4.;
    let width = label_width(label);
    let left = x - match anchor {
        "middle" => width / 2.,
        "end" => width,
        _ => 0.,
    };
    let band = |s: &&Bounds| y - EM < s.bottom && y + EM / 4. > s.top;
    let clear = |start: f64| {
        shapes
            .iter()
            .filter(band)
            .all(|s| start + width <= s.left || start >= s.right)
    };
    if clear(left) {
        return;
    }
    let best = shapes
        .iter()
        .filter(band)
        .flat_map(|s| [s.left - GAP - width, s.right + GAP])
        .filter(|&p| p >= 0. && p + width <= canvas && clear(p))
        .min_by(|a, b| (a - left).abs().total_cmp(&(b - left).abs()));
    // Don't detach a label from the feature it describes.
    if let Some(position) = best.filter(|p| (p - left).abs() <= width + GAP) {
        let _ = write!(out, r#" dx="{:.2}""#, position - left);
    } else {
        // No clear interval: keep the original position and add a light
        // keyline around bold dark glyphs. Do not remove any label.
        out.push_str(r#" font-weight="bold" stroke="white" stroke-width="0.7""#);
    }
}

pub(super) fn label_width(label: &str) -> f64 {
    const EM: f64 = 16.;
    label
        .chars()
        .map(|ch| match ch {
            ' ' | 'i' | 'l' | 'I' | '.' | ',' => 0.32,
            'W' | 'M' | 'w' | 'm' => 1.,
            c if c.is_uppercase() => 0.8,
            c if c.is_ascii() => 0.56,
            _ => 1.,
        })
        .sum::<f64>()
        * EM
}

fn text_style<'a>(row: &mut &'a str) -> Option<(&'a str, Option<&'a str>)> {
    let anchor = value(row, "text-anchor")?;
    if !matches!(anchor, "start" | "middle" | "end") {
        return None;
    }
    let fill = if row.starts_with("fill=") || row.starts_with("[fill=") {
        let token = field(row)?;
        let option = match token.strip_prefix('[') {
            Some(inner) => inner.strip_suffix(']')?,
            None => token,
        };
        Some(paint(option.strip_prefix("fill=")?)?)
    } else {
        None
    };
    Some((anchor, fill))
}

fn text(
    out: &mut String,
    mut row: &str,
    canvas: f64,
    shapes: &[Bounds],
    position: [f64; 4],
) -> Option<()> {
    let (anchor, fill) = text_style(&mut row)?;
    write!(out, r#" text-anchor="{anchor}""#).ok()?;
    if let Some(fill) = fill {
        write!(out, r#" fill="{fill}""#).ok()?;
    } else {
        contrast(out, canvas, shapes, position[0], position[1], anchor, row);
    }
    if row.trim().is_empty() {
        return None;
    }
    out.push('>');
    for ch in row.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out.push_str("</text>");
    Some(())
}

// Inside a requested SVG fence the language marker is sometimes
// consumed by the fence itself. Two explicit dimensions followed by
// drawing primitives are still unambiguous. Never infer a dimension.
pub(super) fn is_compact(body: &str) -> bool {
    let mut fields = body.split_whitespace();
    match fields.next() {
        Some("svg") => true,
        Some(w) if w.parse::<f64>().is_ok() => {
            fields.next().is_some_and(|h| h.parse::<f64>().is_ok())
                && matches!(
                    fields.next(),
                    Some("rect" | "line" | "ellipse" | "circle" | "text")
                )
        }
        _ => false,
    }
}

pub(super) fn expand(body: &str) -> Option<String> {
    if body.len() > MAX_BYTES {
        return None;
    }
    let mut rows = body
        .lines()
        .map(|s| s.trim_start_matches([' ', '\t']))
        .filter(|s| !s.is_empty());
    let mut header = rows.next()?;
    if !is_compact(body) {
        return None;
    }
    if header.split_whitespace().next() == Some("svg") {
        field(&mut header)?;
    }
    let w = number(&mut header, "width", f64::MIN_POSITIVE, 4096.)?;
    let h = number(&mut header, "height", f64::MIN_POSITIVE, 4096.)?;
    if !header.is_empty() {
        return None;
    }
    let mut rows = rows.peekable();
    rows.peek()?;
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#
    );
    let mut shapes = Vec::new();
    let canvas = w.parse::<f64>().ok()?;
    for (i, mut row) in rows.enumerate() {
        if i >= MAX_ELEMENTS
            || row
                .chars()
                .any(|c| (c.is_control() && c != '\t') || matches!(c, '\u{fffe}' | '\u{ffff}'))
        {
            return None;
        }
        let tag = field(&mut row)?;
        let attrs = attributes(tag)?;
        write!(svg, "\n<{tag}").ok()?;
        let mut geometry = [0.0; 4];
        for (index, &attr) in attrs.iter().enumerate() {
            let min = match attr {
                "width" | "height" | "r" | "rx" | "ry" => 0.,
                _ => -8192.,
            };
            let value = number(&mut row, attr, min, 8192.)?;
            geometry[index] = value.parse().ok()?;
            write!(svg, r#" {attr}="{value}""#).ok()?;
        }
        if tag == "text" {
            text(&mut svg, row, canvas, &shapes, geometry)?;
        } else {
            let attr = if tag == "line" { "stroke" } else { "fill" };
            let color = paint(value(&mut row, attr)?)?;
            if let Some(bounds) = Bounds::shape(tag, geometry, color) {
                shapes.push(bounds);
            }
            if !row.is_empty() {
                return None;
            }
            write!(svg, r#" {attr}="{color}"/>"#).ok()?;
        }
    }
    svg.push_str("\n</svg>");
    Some(svg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_attributes_are_local_complete_unique_and_unitless() {
        let body = "circle 18 12 4 red\ntext x=21 y=27 middle Étoile";
        for spec in [
            r#"5. Bloc svg — Image SVG autonome avec xmlns="http://www.w3.org/2000/svg", width="368" et height="132", fond transparent."#,
            r#"1) Block SVG: height="132" width="368""#,
            r#"2. Bloc svg — width="368", height="132". Une couleur."#,
        ] {
            assert_eq!(
                restore_canvas(spec, body),
                Some(format!("svg 368 132\n{body}"))
            );
        }
        for attrs in [
            r#"width="38""#,
            r#"height="22" height="14""#,
            r#"width="7" height="22". Sinon width="18"."#,
            r#"width="0" height="22""#,
            r#"width="1" height="-2""#,
            r#"width="16px" height="22""#,
            r#"width="16.5" height="22""#,
            r#"width="16" height="20%""#,
            r#"width="4097" height="22""#,
            r#"Rectangle avec width="25" et height="30"."#,
            r#"width="40" ou height="50""#,
            r#"width="40" height="50" ou 90 x 100."#,
        ] {
            assert!(
                restore_canvas(&format!("2. Bloc svg — {attrs}"), body).is_none(),
                "{attrs}"
            );
        }
    }

    #[test]
    fn never_repair_a_partial_shape_or_replace_an_existing_canvas() {
        let spec = r#"2. Bloc svg — width="168" height="96"."#;
        for body in [
            "rect 1 4 20 30 red\ntext 5 7 middle",
            "rect x=1 y=2 width=23 fill=black",
            "line 1 1 2 2 blue\ncommentaire",
            "svg 60 40\ncircle 9 8 4 blue",
            "60 40\ncircle 9 8 4 blue",
            "<svg width=\"33\" height=\"22\"></svg>",
            "circle 9 8 4 orange\n<svg/>",
            "",
        ] {
            assert!(restore_canvas(spec, body).is_none(), "{body}");
        }
    }

    #[test]
    fn implicit_label_avoids_dark_ink_without_changing_the_data() {
        let shifted = expand("svg 320 88\nrect 2 3 92 32 #111\ntext 94 22 middle Flux 24").unwrap();
        assert!(shifted.contains(r#"<rect x="2" y="3" width="92" height="32""#));
        assert!(shifted.contains(r#"<text x="94" y="22" text-anchor="middle" dx=""#));
        assert!(shifted.contains(">Flux 24</text>"));
        let explicit =
            expand("svg 320 88\ncircle 60 40 38 black\ntext 60 45 middle fill=white ABC").unwrap();
        assert!(!explicit.contains(" dx=") && !explicit.contains("stroke="));
        let clear = expand("svg 100 50\nrect 0 0 90 8 #000\ntext 50 42 middle Lettre").unwrap();
        assert!(!clear.contains(" dx=") && !clear.contains("stroke="));
    }

    #[test]
    fn implicit_label_remains_on_canvas_when_no_clear_space_is_available() {
        let svg = expand("svg 120 48\nrect 0 0 120 48 black\ntext 60 30 middle Port").unwrap();
        assert!(svg.contains(r#"stroke="white""#) && !svg.contains(" dx="));
        let svg = expand(
            "svg 240 48\nrect 0 0 100 48 black\nrect 175 0 65 48 #000000\ntext 192 30 end 10",
        )
        .unwrap();
        assert!(svg.contains(r#"dx="-"#));
    }
    #[test]
    fn labelled_fields_accept_the_same_names_as_the_generation_guide() {
        let french = "rect x=1 y=2 largeur=55 hauteur=4 couleur=#456789\ncircle cx=4 cy=9 rayon=2 couleur=green\nline 4 9 10 5 couleur=red\ntext x=7 y=18 ancrage=start largeur=5";
        let expected = "svg 95 25\nrect 1 2 55 4 #456789\ncircle 4 9 2 green\nline 4 9 10 5 red\ntext 7 18 start largeur=5";
        let spec = r#"3. Bloc svg — width="95" height="25"."#;
        let restored = restore_canvas(spec, french).unwrap();
        assert_eq!(expand(&restored).unwrap(), expand(expected).unwrap());
        for invalid in [
            french.replace("largeur=55", "hauteur=55"),
            french.replace("rayon=2", "rayon=-2"),
            french.replace("couleur=green", "couleur=url(#a)"),
        ] {
            assert!(restore_canvas(spec, &invalid).is_none());
        }
    }

    #[test]
    fn accepts_named_anchors_but_not_invented_coordinates() {
        let expected = expand("svg 320 88\ntext 26 45 start Test").unwrap();
        for token in ["ancrage start", "anchor=start", "text-anchor start"] {
            assert_eq!(
                expand(&format!("svg 320 88\ntext x=26 y=45 {token} Test")).unwrap(),
                expected
            );
        }
        for row in [
            "text x=26 anchor=start Test",
            "text 26 45 bogus start Test",
            "rect 1 5 9 black",
        ] {
            assert!(expand(&format!("svg 320 88\n{row}")).is_none());
        }
    }

    #[test]
    fn preserves_primitives_order_and_literal_values() {
        let body = "svg 180 100\r\n\
            rect -2 0 170.50 0 #A1b\n\
            circle 7 11 4 Navy\n\
            ellipse 10 5 3 2 #abcdff\n\
            line 0 1 4 9 darkslategray\n\
            text 8 9 middle fill=#abc Orange  0,40 %\n\
            text 14 33 start Orange\n\
            text 16 25 end fill=red Écart";
        assert_eq!(
            expand(body).unwrap(),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="180" height="100" viewBox="0 0 180 100">
<rect x="-2" y="0" width="170.50" height="0" fill="#A1b"/>
<circle cx="7" cy="11" r="4" fill="Navy"/>
<ellipse cx="10" cy="5" rx="3" ry="2" fill="#abcdff"/>
<line x1="0" y1="1" x2="4" y2="9" stroke="darkslategray"/>
<text x="8" y="9" text-anchor="middle" fill="#abc">Orange  0,40 %</text>
<text x="14" y="33" text-anchor="start">Orange</text>
<text x="16" y="25" text-anchor="end" fill="red">Écart</text>
</svg>"##
        );
    }

    #[test]
    fn labels_do_not_change_geometry_or_text() {
        let simple =
            "svg 92 64\nrect 2 3 8 9 #fff\nline 0 0 8 6 red\ntext 8 42 end fill=navy [orange]  0";
        let named = "svg width=92 h=64\nrect x=2 y=3 w=8 height=9 fill=#fff\nline x1 0 y1 0 x2 8 y2 6 stroke red\ntext x 8 y 42 end [fill=navy] [orange]  0";
        assert_eq!(expand(named), Some(expand(simple).unwrap()));
        assert!(expand("svg 40 20\ntext x=1 y=9 start fill a")
            .unwrap()
            .contains(">fill a<"));
    }

    #[test]
    fn names_cannot_hide_missing_or_invalid_fields() {
        for row in [
            "text 42 middle label",
            "text y=3 x=8 start label",
            "text x 8 x 8 end label",
            "text x=1 y=9 start [fill=red label",
            "text x=1 y=9 start [fill=url(x)] label",
            "text x=1 y=9 start [fill=red]",
            "rect x=1 y=9 w=8 h=3 onclick=red",
            "line 1 2 3 4 stroke=red extra",
            "circle cx=8 cy=0 r=-1 blue",
        ] {
            assert!(expand(&format!("svg 32 64\n{row}")).is_none(), "{row}");
        }
    }

    #[test]
    fn svg_language_in_fence_does_not_require_a_duplicate_marker() {
        let bare = "92 64\nrect 0 0 10 5 blue";
        assert_eq!(
            expand(bare).unwrap(),
            expand(&format!("svg {bare}")).unwrap()
        );
        assert!(!is_compact("92 64\nnot an image"));
        assert!(!is_compact("<svg height=\"10\"></svg>"));
        assert!(expand("92\nrect 0 0 10 5 blue").is_none());
    }

    #[test]
    fn markup_is_only_text() {
        let out = expand("svg 8 8\ntext 1 2 start </text><script>'&\"</script>").unwrap();
        assert!(out.contains("&lt;/text&gt;&lt;script&gt;&apos;&amp;&quot;&lt;/script&gt;"));
        assert_eq!(out.matches("</text>").count(), 1);
    }

    #[test]
    fn rejects_other_formats_and_incomplete_drawings() {
        for body in [
            "",
            "<svg></svg>",
            "svg 12 4",
            "svg 0 5\nline 1 2 3 4 blue",
            "svg 10 10 onload=x\ncircle 1 2 3 pink",
            "svg 4097 5\nline 1 2 3 4 teal",
        ] {
            assert!(expand(body).is_none(), "{body:?}");
        }
        for invalid in [
            "image 1 2 3 4 red",
            "svg 1 2",
            "circle 1 2 -1 blue",
            "circle 1 2 1",
            "rect 1 2 -1 4 #aaa",
            "line 1 2 3 4 url(#a)",
            "line 1 2 3 4 red onclick=x",
            "ellipse NaN 4 3 2 gray",
            "rect 1e1 0 1 2 red",
            "rect 3 4 5% 6 blue",
            "circle 1 2 3 #abcde",
            "circle 1 2 3 #ggg",
            "circle 1 2 3 red\"",
            "text 3 2 center Title",
            "text 3 2 start fill=red",
            "text 1 2 end fill=url(x) Title",
            "text 4 2 middle a\0b",
            "text 1 2 start \u{ffff}",
        ] {
            assert!(
                expand(&format!("svg 30 20\ncircle 3 4 2 orange\n{invalid}")).is_none(),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn bounds_work_and_output_size() {
        let mut drawing = format!("svg 1 1\n{}", "circle 0 0 1 green\n".repeat(MAX_ELEMENTS));
        assert!(expand(&drawing).is_some());
        drawing.push_str("circle 0 0 1 green");
        assert!(expand(&drawing).is_none());
        let large = format!("svg 1 1\ntext 0 0 start {}", "&".repeat(MAX_BYTES));
        assert!(expand(&large).is_none());
    }
}
