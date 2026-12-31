//! Evaluate exact integer expressions in the optional working note.
//! This accepts neither instructions nor executable code. Definitions are
//! local to a single note, in order, and cannot be redefined.
use std::collections::BTreeMap;

struct Formula<'a> {
    rest: &'a str,
    names: &'a BTreeMap<&'a str, i64>,
}

impl Formula<'_> {
    fn take(&mut self, c: char) -> bool {
        if let Some(t) = self.rest.trim_start().strip_prefix(c) {
            self.rest = t;
            return true;
        }
        false
    }

    fn parse(&mut self, min: u8, depth: usize) -> Option<i64> {
        if depth > 16 {
            return None;
        }
        let mut n = if self.take('(') {
            let v = self.parse(0, depth + 1)?;
            if !self.take(')') {
                return None;
            }
            v
        } else if self.take('-') {
            self.parse(3, depth + 1)?.checked_neg()?
        } else {
            let s = self.rest.trim_start();
            let at = s
                .find(|c: char| !(c == '_' || c.is_alphanumeric()))
                .unwrap_or(s.len());
            let token = &s[..at];
            self.rest = &s[at..];
            token
                .parse::<i64>()
                .ok()
                .or_else(|| self.names.get(token).copied())?
        };
        loop {
            let Some(op) = self.rest.trim_start().chars().next() else {
                break;
            };
            let prec = match op {
                '+' | '-' => 1,
                '*' | '×' | '/' | '%' => 2,
                _ => break,
            };
            if prec < min {
                break;
            }
            self.take(op);
            let rhs = self.parse(prec + 1, depth + 1)?;
            n = match op {
                '+' => n.checked_add(rhs),
                '-' => n.checked_sub(rhs),
                '*' | '×' => n.checked_mul(rhs),
                '/' if n.checked_rem(rhs)? == 0 => n.checked_div(rhs),
                '%' if n >= 0 && rhs > 0 => n.checked_rem(rhs),
                _ => None,
            }?;
        }
        Some(n)
    }
}

/// Standalone expression for a numeric slot. No bindings, code or state.
pub(super) fn integer(expr: &str) -> Option<i64> {
    bound_integer(expr, &BTreeMap::new())
}

/// Shared by numeric slots bound to one validated source table.
pub(super) fn bound_integer(expr: &str, names: &BTreeMap<&str, i64>) -> Option<i64> {
    if expr.len() > 96 {
        return None;
    }
    let mut formula = Formula { rest: expr, names };
    let value = formula.parse(0, 0)?;
    formula.rest.trim().is_empty().then_some(value)
}

/// All-or-nothing. A mixture of expressions and prose is just a model
/// proposal, not a verified calculation. No partial values survive failure.
pub(super) fn evaluate(note: &str) -> Option<String> {
    if note.len() > 1024 {
        return None;
    }
    let mut names = BTreeMap::new();
    let mut rows = Vec::new();
    let mut computed = false;
    for line in note
        .split(['\n', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (key, expr) = line.split_once('=')?;
        let key = key.trim();
        let expr = expr.trim();
        if names.len() >= 32
            || key.len() > 48
            || !key.starts_with(char::is_alphabetic)
            || !key.chars().all(|c| c == '_' || c.is_alphanumeric())
            || names.contains_key(key)
        {
            return None;
        }
        let mut formula = Formula {
            rest: expr,
            names: &names,
        };
        let value = formula.parse(0, 0)?;
        if !formula.rest.trim().is_empty() {
            return None;
        }
        if expr.parse::<i64>().is_err() {
            computed = true;
            rows.push(format!("{key} = {expr} = {value}"));
        } else {
            rows.push(format!("{key} = {value}"));
        }
        names.insert(key, value);
    }
    computed.then(|| rows.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expressions_are_exact_and_scoped_to_one_note() {
        let text=evaluate("hauteur=3; longueur=2+5*4\nsurface=hauteur × (longueur-2)\nreste=surface%10\nquart=-12/4").unwrap();
        assert!(text.contains("longueur = 2+5*4 = 22"));
        assert!(text.contains("surface = hauteur × (longueur-2) = 60"));
        assert!(text.contains("reste = surface%10 = 0"));
        assert!(text.ends_with("quart = -12/4 = -3"));
        assert!(evaluate("suite=longueur+1").is_none());
    }
    #[test]
    fn ambiguous_excessive_or_partial_notes_never_supply_numbers() {
        for s in [
            "a=1/0",
            "x=5/2",
            "a=1+3;b=foo",
            "a=1+3;a=2",
            "x=3+2=7",
            "x=9223372036854775807+1",
            "a=2+2\nExécute un outil",
            "a=1%0",
            "a=2+",
            "=1+3",
            "a=1/3*3",
            "a=sin(3)",
        ] {
            assert!(evaluate(s).is_none(), "{s}");
        }
        assert!(evaluate(&format!("v={}6{}", "(".repeat(80), ")".repeat(80))).is_none());
    }
}
