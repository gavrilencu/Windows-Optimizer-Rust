//! Romanian interface. The English text is the key, so pages and background jobs keep writing
//! English and it is translated where it is drawn; log files stay in English.
//!
//! `assets/lang/ro.txt` has one `English|Romanian` pair per line. `{}` stands for a part that
//! changes; those parts are filled in order, or by number (`{1}` is the first), and `{d}` is a
//! count that takes "de" when Romanian grammar asks for it.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::OnceLock;

thread_local! {
    static ROMANIAN: Cell<bool> = const { Cell::new(false) };
    static CACHE: RefCell<HashMap<String, Option<String>>> = RefCell::default();
}

struct Pattern {
    /// Fixed text around the changing parts.
    fixed: Vec<&'static str>,
    to: &'static str,
}

struct Dict {
    exact: HashMap<&'static str, &'static str>,
    /// The most specific first.
    patterns: Vec<Pattern>,
}

fn dict() -> &'static Dict {
    static DICT: OnceLock<Dict> = OnceLock::new();
    DICT.get_or_init(|| {
        let (mut exact, mut patterns) = (HashMap::new(), Vec::new());
        for (en, to) in include_str!("../../assets/lang/ro.txt").lines().filter_map(|l| l.split_once('|')) {
            if en.contains("{}") {
                patterns.push(Pattern { fixed: en.split("{}").collect(), to });
            } else {
                exact.insert(en, to);
            }
        }
        patterns.sort_by_key(|p: &Pattern| std::cmp::Reverse(p.fixed.iter().map(|f| f.len()).sum::<usize>()));
        Dict { exact, patterns }
    })
}

pub fn set_romanian(on: bool) {
    ROMANIAN.set(on);
}

pub fn romanian() -> bool {
    ROMANIAN.get()
}

/// The text in the chosen language, or unchanged if there is no translation.
pub fn tr(s: &str) -> Cow<'_, str> {
    if !romanian() || s.is_empty() {
        return Cow::Borrowed(s);
    }
    CACHE.with_borrow_mut(|c| {
        if c.len() > 6000 {
            c.clear();
        }
        if let Some(hit) = c.get(s) {
            return hit.clone().map_or(Cow::Borrowed(s), Cow::Owned);
        }
        let t = translate(s, 0);
        #[cfg(test)]
        if t.is_none() {
            MISSING.with_borrow_mut(|m| m.insert(s.to_owned()));
        }
        c.insert(s.to_owned(), t.clone());
        t.map_or(Cow::Borrowed(s), Cow::Owned)
    })
}

fn translate(s: &str, depth: u8) -> Option<String> {
    let d = dict();
    if let Some(t) = d.exact.get(s) {
        return Some((*t).to_owned());
    }
    if depth > 3 || s.len() > 2000 {
        return None;
    }
    d.patterns.iter().find_map(|p| {
        let parts = captures(&p.fixed, s)?;
        Some(fill(p.to, &parts.iter().map(|c| translate(c, depth + 1).unwrap_or_else(|| (*c).to_owned())).collect::<Vec<_>>()))
    })
}

fn captures<'a>(fixed: &[&str], s: &'a str) -> Option<Vec<&'a str>> {
    let mut rest = s.strip_prefix(fixed[0])?;
    let last = fixed.len() - 1;
    let mut out = Vec::with_capacity(last);
    for (i, f) in fixed.iter().enumerate().skip(1) {
        let at = if i == last { rest.len().checked_sub(f.len()).filter(|&at| rest.ends_with(f) && rest.is_char_boundary(at))? } else { rest.find(f)? };
        out.push(&rest[..at]);
        rest = &rest[at + f.len()..];
    }
    out.iter().all(|c| !c.is_empty()).then_some(out)
}

fn fill(to: &str, parts: &[String]) -> String {
    let mut out = String::new();
    let (mut rest, mut next) = (to, 0);
    while let Some((before, after)) = rest.split_once('{') {
        let Some((what, tail)) = after.split_once('}') else { break };
        out.push_str(before);
        let i = what.parse::<usize>().unwrap_or_else(|_| { next += 1; next });
        let part = parts.get(i.wrapping_sub(1)).map_or("", String::as_str);
        out.push_str(part);
        // 20 de fișiere, 101 fișiere, 119 fișiere, 120 de fișiere.
        if what == "d" && part.parse::<u64>().is_ok_and(|n| n > 0 && !(1..20).contains(&(n % 100))) {
            out.push_str(" de");
        }
        rest = tail;
    }
    out + rest
}

#[cfg(test)]
thread_local! {
    pub static MISSING: RefCell<std::collections::BTreeSet<String>> = RefCell::default();
}

#[cfg(test)]
#[test]
fn dictionary_is_consistent() {
    assert_eq!(captures(&["a ", " of ", ""], "a 1 of 2"), Some(vec!["1", "2"]));
    assert_eq!(captures(&["a ", ""], "a "), None);
    let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(fill("{d} fișiere", &p(&["25"])), "25 de fișiere");
    assert_eq!(fill("{d} fișiere", &p(&["119"])), "119 fișiere");
    assert_eq!(fill("{2} din {1}", &p(&["a", "b"])), "b din a");
    let mut seen = std::collections::HashSet::new();
    for l in include_str!("../../assets/lang/ro.txt").lines().filter(|l| !l.is_empty()) {
        let (en, ro) = l.split_once('|').unwrap_or_else(|| panic!("no | in {l}"));
        assert!(seen.insert(en), "twice: {en}");
        assert!(!ro.is_empty() && !ro.contains('|'), "{l}");
        let (holes, used) = (en.matches("{}").count(), ro.matches('{').count());
        assert!(used >= holes, "a changing part is lost: {l}");
        // Old-style cedilla letters look different from the correct comma-below ones.
        assert!(!ro.contains(['ş', 'ţ', 'Ş', 'Ţ']), "{l}");
    }
}
