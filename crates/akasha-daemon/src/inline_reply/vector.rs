//! A compact spelling of SVG primitives. Only the author chooses the
//! geometry, paint, text and drawing order. Never repair a partial drawing.
use std::fmt::Write;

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
    let named =
        |name: &str| name == attr || matches!((name, attr), ("w", "width") | ("h", "height"));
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
fn paint(value: &str) -> Option<&str> {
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

fn text(out: &mut String, mut row: &str) -> Option<()> {
    let anchor = field(&mut row)?;
    if !matches!(anchor, "start" | "middle" | "end") {
        return None;
    }
    write!(out, r#" text-anchor="{anchor}""#).ok()?;
    if row.starts_with("fill=") || row.starts_with("[fill=") {
        let token = field(&mut row)?;
        let option = match token.strip_prefix('[') {
            Some(inner) => inner.strip_suffix(']')?,
            None => token,
        };
        let fill = paint(option.strip_prefix("fill=")?)?;
        write!(out, r#" fill="{fill}""#).ok()?;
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
    for (i, mut row) in rows.enumerate() {
        if i >= MAX_ELEMENTS
            || row
                .chars()
                .any(|c| (c.is_control() && c != '\t') || matches!(c, '\u{fffe}' | '\u{ffff}'))
        {
            return None;
        }
        let tag = field(&mut row)?;
        let attrs: &[&str] = match tag {
            "rect" => &["x", "y", "width", "height"],
            "circle" => &["cx", "cy", "r"],
            "ellipse" => &["cx", "cy", "rx", "ry"],
            "line" => &["x1", "y1", "x2", "y2"],
            "text" => &["x", "y"],
            _ => return None,
        };
        write!(svg, "\n<{tag}").ok()?;
        for &attr in attrs {
            let min = match attr {
                "width" | "height" | "r" | "rx" | "ry" => 0.,
                _ => -8192.,
            };
            let value = number(&mut row, attr, min, 8192.)?;
            write!(svg, r#" {attr}="{value}""#).ok()?;
        }
        if tag == "text" {
            text(&mut svg, row)?;
        } else {
            let attr = if tag == "line" { "stroke" } else { "fill" };
            let color = paint(value(&mut row, attr)?)?;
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
