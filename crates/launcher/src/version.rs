//! Version numbers and the ranges that mods ask for, as Fabric Loader reads them.
use std::cmp::Ordering;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Version {
    numbers: Vec<u64>,
    /// `Some("")` comes before every pre-release, as in the range `>=1.2-`.
    pre: Option<String>,
}

impl Version {
    fn parse(text: &str) -> Option<Self> {
        let text = text.split('+').next()?;
        let (numbers, pre) = match text.split_once('-') {
            Some((numbers, pre)) => (numbers, Some(pre.to_owned())),
            None => (text, None),
        };
        let numbers = numbers.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<_>>>()?;
        Some(Self { numbers, pre })
    }

    fn number(&self, i: usize) -> u64 {
        self.numbers.get(i).copied().unwrap_or(0)
    }

    fn starts_like(&self, other: &Self, count: usize) -> bool {
        (0..count).all(|i| self.number(i) == other.number(i))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let numbers = (0..self.numbers.len().max(other.numbers.len())).map(|i| self.number(i).cmp(&other.number(i))).find(|o| o.is_ne());
        numbers.unwrap_or_else(|| match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
            (Some(a), Some(b)) => compare_pre(a, b),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_pre(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.split('.').filter(|p| !p.is_empty()), b.split('.').filter(|p| !p.is_empty()));
    loop {
        let order = match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (None, _) => Ordering::Less,
            (_, None) => Ordering::Greater,
            (Some(a), Some(b)) => match (a.parse::<u64>(), b.parse::<u64>()) {
                (Ok(a), Ok(b)) => a.cmp(&b),
                (Ok(_), _) => Ordering::Less,
                (_, Ok(_)) => Ordering::Greater,
                _ => a.cmp(b),
            },
        };
        if order.is_ne() {
            return order;
        }
    }
}

/// Whether a version fits one of the ranges. What cannot be understood counts as fitting: Fabric has the last word.
pub fn fits(version: &str, ranges: &[String]) -> bool {
    ranges.is_empty() || ranges.iter().any(|range| range.split_whitespace().all(|term| fits_term(version, term)))
}

fn fits_term(text: &str, term: &str) -> bool {
    if term == "*" {
        return true;
    }
    let operator = [">=", "<=", ">", "<", "=", "~", "^"].into_iter().find(|o| term.starts_with(o)).unwrap_or("");
    let wanted = &term[operator.len()..];
    let Some(version) = Version::parse(text) else { return operator != "=" || text == wanted };

    // 1.2.x: the numbers before the x must be the same.
    let parts: Vec<_> = wanted.split('.').collect();
    if let Some(count) = parts.iter().position(|p| matches!(*p, "x" | "X" | "*")) {
        return Version::parse(&parts[..count].join(".")).is_none_or(|w| version.starts_like(&w, count));
    }
    let Some(wanted) = Version::parse(wanted) else { return true };
    match operator {
        ">=" => version >= wanted,
        "<=" => version <= wanted,
        ">" => version > wanted,
        "<" => version < wanted,
        "~" => version >= wanted && version.starts_like(&wanted, 2),
        "^" => version >= wanted && version.starts_like(&wanted, 1),
        _ => version.cmp(&wanted).is_eq(),
    }
}

#[cfg(test)]
mod tests {
    use super::fits;

    #[test]
    fn ranges() {
        let check = |version: &str, range: &str| fits(version, &[range.to_owned()]);
        for (version, range) in [
            ("26.3", "~26.3"), ("26.3", ">=26.3"), ("26.3", "26.3.x"), ("26.3", "26.x"), ("26.3", "*"), ("26.3", ">=26.3-rc.1 <26.4-"),
            ("0.150.0+26.3", ">=0.149.2"), ("0.150.0+26.3", "0.150.0"), ("1.9.4", "^1.2"), ("25", ">=25"), ("1.0-beta.10", ">1.0-beta.9"), ("odd", ">=1"),
        ] {
            assert!(check(version, range), "{version} fits {range}");
        }
        for (version, range) in [("26.3", "~26.2"), ("26.3", "26.2.x"), ("26.3", "<26.3"), ("26.3-rc.1", ">=26.3"), ("26.4-alpha.1", "<26.4-"), ("2.0", "^1.2"), ("26.3", "1.21.11")] {
            assert!(!check(version, range), "{version} does not fit {range}");
        }
        assert!(fits("26.3", &["26.2".into(), "26.3".into()]));
    }
}
