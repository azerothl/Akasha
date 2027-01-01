//! Evaluate exact integer expressions in the optional working note.
//! This accepts neither instructions nor executable code. Definitions are
//! local to a single note, in order, and cannot be redefined.
use std::collections::BTreeMap;

mod sources;
use sources::Quantity;
pub(super) use sources::Sources;

struct Formula<'a, 's> {
    rest: &'a str,
    names: &'a BTreeMap<&'a str, i64>,
    sources: Option<&'s Sources>,
}

impl<'a, 's> Formula<'a, 's> {
    fn take(&mut self, c: char) -> bool {
        if let Some(t) = self.rest.trim_start().strip_prefix(c) {
            self.rest = t;
            return true;
        }
        false
    }

    // Numeric functions accept only bounded lists of exact expressions.
    // The alternate separator lets comma-delimited tables use the same grammar.
    fn aggregate(&mut self, token: &str, depth: usize) -> Option<Quantity<'s>> {
        let mut values = Vec::new();
        let mut group = Quantity::scalar(0);
        loop {
            if values.len() == 64 {
                return None;
            }
            let term = self.parse(0, depth + 1)?;
            if values.is_empty() {
                group.units = term.units;
            } else if group.units != term.units {
                return None;
            }
            group.repeated |= term.repeated || group.used & term.used != 0;
            group.used |= term.used;
            values.push(term.value);
            if self.take(')') {
                break;
            }
            if !self.take('|') && !self.take(',') {
                return None;
            }
        }
        if token.eq_ignore_ascii_case("count") {
            group.units.clear();
        }
        group.value = reduction(token, values)?;
        Some(group)
    }

    fn parse(&mut self, min: u8, depth: usize) -> Option<Quantity<'s>> {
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
            let mut term = self.parse(3, depth + 1)?;
            term.value = term.value.checked_neg()?;
            term
        } else {
            let s = self.rest.trim_start();
            let at = s
                .find(|c: char| !(c == '_' || c.is_alphanumeric()))
                .unwrap_or(s.len());
            let token = &s[..at];
            self.rest = &s[at..];
            if token.starts_with(char::is_alphabetic) && self.take('(') {
                self.aggregate(token, depth)?
            } else if let Some(sources) = self.sources {
                sources.lookup(token)?
            } else if let Ok(value) = token.parse::<i64>() {
                Quantity::scalar(value)
            } else {
                Quantity::scalar(*self.names.get(token)?)
            }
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
            n.combine(op, &rhs)?;
            let (left, rhs) = (n.value, rhs.value);
            n.value = match op {
                '+' => left.checked_add(rhs),
                '-' => left.checked_sub(rhs),
                '*' | '×' => left.checked_mul(rhs),
                '/' => exact_quotient(left, rhs),
                '%' if left >= 0 && rhs > 0 => left.checked_rem(rhs),
                _ => None,
            }?;
        }
        Some(n)
    }
}

// The model can also select an operation over the complete set of
// retained, compatible scalar operands. Keep one arithmetic implementation
// for both forms, including overflow and exactness of integer division.
pub(super) fn reduction(token: &str, mut values: Vec<i64>) -> Option<i64> {
    let n = values.len();
    if !(1..=64).contains(&n) {
        return None;
    }
    // At most 64 i64 operands fit in an i128 accumulator regardless of
    // order. Require an exact quotient and narrow only the final value.
    let divide = |numbers: &[i64], divisor: i128| {
        let total: i128 = numbers.iter().copied().map(i128::from).sum();
        if total.checked_rem(divisor)? != 0 {
            return None;
        }
        i64::try_from(total.checked_div(divisor)?).ok()
    };
    match token.to_ascii_lowercase().as_str() {
        "min" => values.into_iter().min(),
        "max" => values.into_iter().max(),
        "count" => Some(n as i64),
        "range" => values.iter().max()?.checked_sub(*values.iter().min()?),
        "sum" => divide(&values, 1),
        "avg" => divide(&values, n as i128),
        "median" => {
            values.sort_unstable();
            if n % 2 == 1 {
                Some(values[n / 2])
            } else {
                divide(&values[n / 2 - 1..=n / 2], 2)
            }
        }
        _ => None,
    }
}

fn exact_quotient(a: i64, b: i64) -> Option<i64> {
    if a.checked_rem(b)? != 0 {
        return None;
    }
    a.checked_div(b)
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
    let mut formula = Formula {
        rest: expr,
        names,
        sources: None,
    };
    let value = formula.parse(0, 0)?;
    formula.rest.trim().is_empty().then_some(value.value)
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
            sources: None,
        };
        let value = formula.parse(0, 0)?.value;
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
    fn bounded_functions_use_the_same_checked_arithmetic_and_grounding() {
        let inputs = Sources::read("5; 7; 9; 13", "");
        assert_eq!(inputs.resolve("sum(5|7|9)-max(5,9)"), Some(12));
        assert_eq!(inputs.resolve("median(13|5|9|7)+min(5|9)"), Some(13));
        assert_eq!(inputs.resolve("AVG(5,9)*count(13,5,9)"), Some(21));
        assert_eq!(inputs.resolve("median(5|9|7)"), Some(7));
        for expr in [
            "avg(5|0)",
            "x(7)",
            "sum(7,)",
            "sum(7|12)",
            "min()",
            "5+4",
            "median(0,9)",
            "sum(5||9)",
        ] {
            assert_eq!(inputs.resolve(expr), None, "{expr}");
        }
        assert_eq!(integer("sum(9223372036854775807|1)"), None);
        assert!(integer(&format!("{}1{}", "max(".repeat(17), ")".repeat(17))).is_none());
    }

    #[test]
    fn exact_reductions_do_not_depend_on_intermediate_i64_overflow() {
        for edge in [i64::MAX, i64::MIN] {
            assert_eq!(reduction("sum", vec![edge, edge]), None);
            assert_eq!(reduction("avg", vec![edge; 64]), Some(edge));
            assert_eq!(reduction("median", vec![edge; 64]), Some(edge));
            assert_eq!(reduction("avg", vec![edge; 65]), None);
        }
        for values in [
            vec![i64::MAX, 1, -1],
            vec![i64::MAX, -1, 1],
            vec![1, -1, i64::MAX],
        ] {
            assert_eq!(reduction("sum", values), Some(i64::MAX));
        }
        assert_eq!(reduction("sum", vec![i64::MIN, -1, 1]), Some(i64::MIN));
        assert_eq!(reduction("avg", vec![i64::MAX, i64::MAX - 1]), None);
        assert_eq!(reduction("median", vec![i64::MIN, i64::MIN + 1]), None);
        assert_eq!(reduction("median", vec![i64::MIN, i64::MAX]), None);
        assert_eq!(reduction("range", vec![i64::MIN, i64::MAX]), None);
        assert_eq!(
            integer("avg(5000000000000000000|5000000000000000000)"),
            Some(5_000_000_000_000_000_000)
        );
        assert_eq!(integer("9223372036854775807+1"), None);
    }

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
