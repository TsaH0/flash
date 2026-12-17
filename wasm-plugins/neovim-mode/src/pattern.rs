//! Vim's search patterns as the host's regular expressions.

/// A translated pattern. `\zs` and `\ze` are empty groups in it, `start`
/// and `end`: where the match really starts and ends.
#[derive(Debug, Clone, Default)]
pub struct Re {
    pub re: String,
    /// The host's number of each `\(` group, `\1` first.
    pub groups: Vec<usize>,
    pub zs: Option<usize>,
    pub ze: Option<usize>,
}

/// One match's groups' byte ranges, the whole match first.
pub type Caps = Vec<Option<(usize, usize)>>;

impl Re {
    /// Where a match starts and ends.
    pub fn span(&self, caps: &Caps) -> (usize, usize) {
        let (s, e) = caps.first().copied().flatten().unwrap_or_default();
        let mark = |g: Option<usize>| g.and_then(|g| caps.get(g).copied().flatten()).map(|g| g.0);
        let s = mark(self.zs).unwrap_or(s);
        (s, mark(self.ze).unwrap_or(e).max(s))
    }
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Magic {
    VeryNo,
    No,
    Yes,
    Very,
}

const CLASSES: &[(char, &str, &str)] = &[
    ('s', " \\t", ""),
    ('S', " \\t\\n", "^"),
    ('d', "0-9", ""),
    ('D', "0-9\\n", "^"),
    ('w', "0-9A-Za-z_", ""),
    ('W', "0-9A-Za-z_\\n", "^"),
    ('a', "A-Za-z", ""),
    ('A', "A-Za-z\\n", "^"),
    ('l', "a-z", ""),
    ('L', "a-z\\n", "^"),
    ('u', "A-Z", ""),
    ('U', "A-Z\\n", "^"),
    ('x', "0-9A-Fa-f", ""),
    ('X', "0-9A-Fa-f\\n", "^"),
    ('h', "A-Za-z_", ""),
    ('H', "A-Za-z_\\n", "^"),
    ('o', "0-7", ""),
    ('O', "0-7\\n", "^"),
    ('i', "\\w", ""),
    ('k', "\\w", ""),
    ('I', "A-Za-z_", ""),
    ('K', "A-Za-z_", ""),
    ('f', "\\w./~+,#$%=-", ""),
    ('F', "A-Za-z_./~+,#$%=-", ""),
    ('p', "\\x20-\\x7e\\x{a0}-\\x{10ffff}", ""),
    ('P', "\\x20-/:-\\x7e\\x{a0}-\\x{10ffff}", ""),
];

/// Whether an upper case letter was typed as itself (`smartcase`); one
/// after a backslash is an atom's name.
fn has_upper(pat: &str) -> bool {
    let mut chars = pat.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c.is_uppercase() {
            return true;
        }
    }
    false
}

fn literal(out: &mut String, c: char) {
    if c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_' && !c.is_ascii_whitespace() {
        out.push('\\');
    }
    out.push(c);
}

/// `pat` as a regular expression; `ic` and `scs` are `ignorecase` and
/// `smartcase`. The error names what has no counterpart.
pub fn translate(pat: &str, ic: bool, scs: bool) -> Result<Re, String> {
    let chars: Vec<char> = pat.chars().collect();
    let mut re = Re::default();
    let mut out = String::new();
    let mut magic = Magic::Yes;
    let mut case = None;
    let mut opened = 0;
    // Whether something to repeat came before, and whether an alternative
    // starts here (`^` and `*` depend on it).
    let (mut atom, mut start) = (false, true);
    let mut i = 0;
    while i < chars.len() {
        let mut c = chars[i];
        i += 1;
        let escaped = c == '\\' && i < chars.len();
        if escaped {
            c = chars[i];
            i += 1;
        }
        let plain_special = match c {
            '^' | '$' => true,
            '.' | '*' | '[' | '~' => magic >= Magic::Yes,
            '=' | '?' | '+' | '{' | '(' | ')' | '|' | '<' | '>' | '&' | '@' | '%' => {
                magic == Magic::Very
            }
            _ => false,
        };
        let special = match c {
            '^' | '$' if escaped => false,
            '.' | '*' | '[' | '~' | '=' | '?' | '+' | '{' | '(' | ')' | '|' | '<' | '>' | '&'
            | '@' | '%' => plain_special != escaped,
            _ => plain_special || (escaped && (c.is_alphanumeric() || c == '_')),
        };
        let was_start = std::mem::replace(&mut start, false);
        if !special {
            literal(&mut out, c);
            atom = true;
            continue;
        }
        let here = atom;
        atom = true;
        match c {
            '^' if was_start || magic == Magic::Very => {
                out.push('^');
                atom = false;
                start = true;
            }
            '^' => out.push_str("\\^"),
            '$' => {
                let rest: String = chars[i..].iter().collect();
                let ends = rest.is_empty()
                    || magic == Magic::Very
                    || ["\\|", "\\)", "\\n", "\\&"]
                        .iter()
                        .any(|e| rest.starts_with(e));
                out.push_str(if ends { "$" } else { "\\$" });
            }
            '.' => out.push('.'),
            '*' if !here => out.push_str("\\*"),
            '*' => out.push('*'),
            '+' => out.push('+'),
            '=' | '?' => out.push('?'),
            '{' => {
                let Some(close) = chars[i..].iter().position(|&c| c == '}') else {
                    return Err("\\{ without }".to_owned());
                };
                let body: String = chars[i..i + close].iter().collect();
                i += close + 1;
                let body = body.trim_end_matches('\\');
                let (body, lazy) = match body.strip_prefix('-') {
                    Some(b) => (b, "?"),
                    None => (body, ""),
                };
                match body.split_once(',') {
                    _ if body.is_empty() || body == "," => out.push('*'),
                    Some(("", max)) => out.push_str(&format!("{{0,{max}}}")),
                    _ => out.push_str(&format!("{{{body}}}")),
                }
                out.push_str(lazy);
            }
            '(' => {
                opened += 1;
                re.groups.push(opened);
                out.push('(');
                (atom, start) = (false, true);
            }
            ')' => out.push(')'),
            '|' => {
                out.push('|');
                (atom, start) = (false, true);
            }
            '<' => {
                out.push_str("\\b{start}");
                atom = false;
            }
            '>' => {
                out.push_str("\\b{end}");
                atom = false;
            }
            '%' => {
                let next = chars.get(i).copied();
                i += 1;
                match next {
                    Some('(') => {
                        out.push_str("(?:");
                        (atom, start) = (false, true);
                    }
                    Some('^') => out.push_str("\\A"),
                    Some('$') => out.push_str("\\z"),
                    Some(c @ ('d' | 'x' | 'u' | 'U')) => {
                        let radix = if c == 'd' { 10 } else { 16 };
                        let from = i;
                        while chars.get(i).is_some_and(|c| c.is_digit(radix)) {
                            i += 1;
                        }
                        let digits: String = chars[from..i].iter().collect();
                        match u32::from_str_radix(&digits, radix)
                            .ok()
                            .and_then(char::from_u32)
                        {
                            Some(c) => literal(&mut out, c),
                            None => return Err(format!("\\%{c}: bad character")),
                        }
                    }
                    Some(c) => return Err(format!("\\%{c} is not supported")),
                    None => return Err("\\% at the end".to_owned()),
                }
            }
            '[' => match collection(&chars[i..]) {
                Some((set, used)) => {
                    out.push_str(&set);
                    i += used;
                }
                None => out.push_str("\\["),
            },
            '~' => return Err("~ (the last substitute string) is not supported".to_owned()),
            '&' => return Err("\\& is not supported".to_owned()),
            '@' => return Err("look-around (\\@) is not supported".to_owned()),
            // Escaped letters and digits.
            'v' | 'm' | 'M' | 'V' | 'c' | 'C' | 'Z' => {
                match c {
                    'v' => magic = Magic::Very,
                    'm' => magic = Magic::Yes,
                    'M' => magic = Magic::No,
                    'V' => magic = Magic::VeryNo,
                    'c' => case = Some(true),
                    'C' => case = Some(false),
                    _ => {}
                }
                (atom, start) = (here, was_start);
            }
            'n' => {
                out.push_str("\\r?\\n");
                (atom, start) = (false, true);
            }
            't' => out.push_str("\\t"),
            'r' => out.push_str("\\r"),
            'e' => out.push_str("\\x1b"),
            'b' => out.push_str("\\x08"),
            'z' if matches!(chars.get(i), Some('s' | 'e')) => {
                opened += 1;
                // The last of several counts.
                let (group, name) = match chars[i] {
                    's' => (&mut re.zs, "(?P<start>)"),
                    _ => (&mut re.ze, "(?P<end>)"),
                };
                *group = Some(opened);
                out = out.replace(name, "()");
                i += 1;
                out.push_str(name);
                (atom, start) = (false, was_start);
            }
            '_' => {
                let next = chars.get(i).copied();
                i += 1;
                match next {
                    Some('.') => out.push_str("(?s:.)"),
                    Some('^') => out.push('^'),
                    Some('$') => out.push('$'),
                    Some('[') => match collection(&chars[i..]) {
                        Some((set, used)) => {
                            out.push_str(&format!("(?:{set}|\\n)"));
                            i += used;
                        }
                        None => return Err("\\_[ without ]".to_owned()),
                    },
                    Some(c) => match CLASSES.iter().find(|k| k.0 == c) {
                        Some((_, set, not)) => {
                            out.push_str(&format!("(?:[{not}{set}]|\\n)"));
                        }
                        None => return Err(format!("\\_{c} is not supported")),
                    },
                    None => return Err("\\_ at the end".to_owned()),
                }
            }
            '1'..='9' => return Err(format!("\\{c} in a pattern is not supported")),
            c => match CLASSES.iter().find(|k| k.0 == c) {
                Some((_, set, not)) => out.push_str(&format!("[{not}{set}]")),
                None => literal(&mut out, c),
            },
        }
    }
    let ignore = case.unwrap_or(ic && !(scs && has_upper(pat)));
    re.re = format!("(?m{}){out}", if ignore { "i" } else { "" });
    Ok(re)
}

/// `[...]` from after its `[`: the set, and the characters it took. `None`
/// if it is not closed (then `[` is itself).
fn collection(chars: &[char]) -> Option<(String, usize)> {
    let mut out = String::from("[");
    let mut i = 0;
    if chars.first() == Some(&'^') {
        out.push('^');
        i = 1;
    }
    let first = i;
    if i == 1 {
        // Not a line break either.
        out.push_str("\\n");
    }
    loop {
        let c = *chars.get(i)?;
        i += 1;
        match c {
            ']' if i - 1 > first => break,
            '[' if chars.get(i) == Some(&':') => {
                let rest: String = chars[i..].iter().take(12).collect();
                match rest.find(":]") {
                    Some(end) if end > 1 => {
                        out.push('[');
                        out.push_str(&rest[..end + 2]);
                        i += end + 2;
                    }
                    _ => out.push_str("\\["),
                }
            }
            '\\' => {
                let next = *chars.get(i)?;
                match next {
                    'n' | 't' | 'r' => {
                        out.push('\\');
                        out.push(next);
                        i += 1;
                    }
                    'e' => {
                        out.push_str("\\x1b");
                        i += 1;
                    }
                    ']' | '^' | '-' | '\\' => {
                        out.push('\\');
                        out.push(next);
                        i += 1;
                    }
                    _ => out.push_str("\\\\"),
                }
            }
            '-' => out.push('-'),
            c if c.is_ascii_punctuation() => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(']');
    Some((out, i))
}

/// `text` as a pattern that matches only itself (`*`).
pub fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(c, '\\' | '/' | '.' | '*' | '[' | ']' | '~' | '^' | '$') {
            out.push('\\');
        }
        if c == '\n' {
            out.push_str("\\n");
        } else {
            out.push(c);
        }
    }
    out
}

/// What `\u`, `\l`, `\U` and `\L` do to what follows.
#[derive(Default)]
struct Case {
    one: Option<bool>,
    all: Option<bool>,
}

impl Case {
    fn push(&mut self, out: &mut String, text: &str) {
        for c in text.chars() {
            match self.one.take().or(self.all) {
                Some(true) => out.extend(c.to_uppercase()),
                Some(false) => out.extend(c.to_lowercase()),
                None => out.push(c),
            }
        }
    }
}

/// A `:s` replacement for one match; `group(n)` is the text of `\n`.
pub fn expand(with: &str, group: &dyn Fn(usize) -> String) -> String {
    let mut out = String::new();
    let mut case = Case::default();
    let mut chars = with.chars();
    while let Some(c) = chars.next() {
        match c {
            '&' => case.push(&mut out, &group(0)),
            '\\' => match chars.next() {
                Some(n @ '0'..='9') => case.push(&mut out, &group(n as usize - '0' as usize)),
                Some('r' | 'n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('u') => case.one = Some(true),
                Some('l') => case.one = Some(false),
                Some('U') => case.all = Some(true),
                Some('L') => case.all = Some(false),
                Some('e' | 'E') => case = Case::default(),
                Some(c) => case.push(&mut out, c.encode_utf8(&mut [0; 4])),
                None => out.push('\\'),
            },
            c => case.push(&mut out, c.encode_utf8(&mut [0; 4])),
        }
    }
    out
}
