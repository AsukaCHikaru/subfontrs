//! A small CSS parser, plus the `@font-face` and `font-family` handling.
//!
//! Output formatting reproduces cssnano's, which is what subfont ran.

use std::collections::BTreeMap;
use std::ops::Range;

pub struct Declaration {
    pub prop: String,
    pub value: String,
    pub important: bool,
    /// Where `value` sits in the source, excluding `!important`
    pub span: Range<usize>,
}

pub enum Node {
    Rule {
        selector: String,
        children: Vec<Node>,
    },
    AtRule {
        name: String,
        params: String,
        children: Vec<Node>,
        span: Range<usize>,
    },
    Declaration(Declaration),
}

pub fn parse(source: &str) -> Result<Vec<Node>, String> {
    let mut parser = Parser { source, at: 0 };
    let nodes = parser.block();
    if parser.at < source.len() {
        return Err(format!("unexpected `}}` at byte {}", parser.at));
    }
    Ok(nodes)
}

struct Parser<'a> {
    source: &'a str,
    at: usize,
}

impl Parser<'_> {
    fn byte(&self) -> Option<u8> {
        self.source.as_bytes().get(self.at).copied()
    }

    /// Steps over one comment, string, escape or plain byte.
    fn skip_token(&mut self) {
        let rest = &self.source.as_bytes()[self.at..];
        self.at += match rest[0] {
            b'/' if rest.starts_with(b"/*") => self.source[self.at..]
                .find("*/")
                .map_or(rest.len(), |end| end + 2),
            b'\\' => rest.len().min(2),
            quote @ (b'"' | b'\'') => {
                let mut end = 1;
                while end < rest.len() && rest[end] != quote {
                    end += if rest[end] == b'\\' { 2 } else { 1 };
                }
                rest.len().min(end + 1)
            }
            _ => 1,
        };
    }

    /// Advances to the next `{`, `}` or `;` that isn't nested in parentheses.
    fn skip_to_delimiter(&mut self) {
        let mut depth = 0;
        while let Some(byte) = self.byte() {
            match byte {
                b'{' | b'}' | b';' if depth == 0 => return,
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            self.skip_token();
        }
    }

    fn block(&mut self) -> Vec<Node> {
        let mut nodes = Vec::new();
        while let Some(byte) = self.byte() {
            if byte == b'}' {
                break;
            }
            if byte == b';'
                || byte.is_ascii_whitespace()
                || self.source[self.at..].starts_with("/*")
            {
                self.skip_token();
                continue;
            }

            let start = self.at;
            self.skip_to_delimiter();
            let prelude = start..self.at;
            let has_block = self.byte() == Some(b'{');
            let children = if has_block {
                self.at += 1;
                let children = self.block();
                self.at = self.source.len().min(self.at + 1);
                children
            } else {
                Vec::new()
            };

            if byte == b'@' {
                let text = strip_comments(&self.source[prelude.start + 1..prelude.end]);
                let name_end = text
                    .find(|c: char| !c.is_alphanumeric() && c != '-')
                    .unwrap_or(text.len());
                nodes.push(Node::AtRule {
                    name: text[..name_end].to_lowercase(),
                    params: text[name_end..].trim().to_string(),
                    children,
                    span: start..self.at,
                });
            } else if has_block {
                let selector = strip_comments(&self.source[prelude]).trim().to_string();
                nodes.push(Node::Rule { selector, children });
            } else if let Some(declaration) = self.declaration(prelude) {
                nodes.push(Node::Declaration(declaration));
            }
        }
        nodes
    }

    fn declaration(&self, range: Range<usize>) -> Option<Declaration> {
        let text = &self.source[range.clone()];
        let colon = text.find(':')?;
        let mut value = text[colon + 1..].trim();
        let start = range.start
            + colon
            + 1
            + (text[colon + 1..].len() - text[colon + 1..].trim_start().len());

        let mut important = false;
        if let Some(bang) = value.rfind('!') {
            if value[bang + 1..].trim().eq_ignore_ascii_case("important") {
                important = true;
                value = value[..bang].trim_end();
            }
        }
        let prop = text[..colon].trim();
        Some(Declaration {
            prop: if prop.starts_with("--") {
                prop.to_string()
            } else {
                prop.to_lowercase()
            },
            value: strip_comments(value).trim().to_string(),
            important,
            span: start..start + value.len(),
        })
    }
}

fn strip_comments(text: &str) -> String {
    let mut parser = Parser {
        source: text,
        at: 0,
    };
    let mut out = String::new();
    while parser.at < text.len() {
        let start = parser.at;
        parser.skip_token();
        while !text.is_char_boundary(parser.at) {
            parser.at += 1;
        }
        if !text[start..].starts_with("/*") {
            out.push_str(&text[start..parser.at]);
        }
    }
    out
}

fn split_by_commas(value: &str) -> Vec<String> {
    let mut parser = Parser {
        source: value,
        at: 0,
    };
    let mut parts = Vec::new();
    let mut start = 0;
    while let Some(byte) = parser.byte() {
        if byte == b',' {
            parts.push(value[start..parser.at].trim().to_string());
            start = parser.at + 1;
        }
        parser.skip_token();
    }
    parts.push(value[start..].trim().to_string());
    parts
}

pub fn unquote(value: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

pub fn parse_font_family(value: &str) -> Vec<String> {
    split_by_commas(value)
        .iter()
        .map(|family| unquote(family).to_string())
        .collect()
}

/// A self-hosted `@font-face` with a single woff2 source.
pub struct FontFace {
    pub family: String,
    pub weight: String,
    pub style: String,
    /// Root-relative url of the font file
    pub url: String,
    pub has_unicode_range: bool,
    /// Descriptors as written, except `src`
    descriptors: BTreeMap<String, String>,
    /// Source text with the url made root-relative and unquoted
    text: String,
}

pub fn parse_font_faces(source: &str) -> Result<Vec<FontFace>, String> {
    parse(source)?
        .into_iter()
        .map(|node| match node {
            Node::AtRule {
                name,
                children,
                span,
                ..
            } if name == "font-face" => parse_font_face(source, children, span),
            _ => Err("only @font-face rules are supported next to @font-face rules".to_string()),
        })
        .collect()
}

fn parse_font_face(
    source: &str,
    children: Vec<Node>,
    span: Range<usize>,
) -> Result<FontFace, String> {
    let mut descriptors = BTreeMap::new();
    let mut src = None;
    for child in children {
        let Node::Declaration(declaration) = child else {
            return Err("unexpected rule inside @font-face".to_string());
        };
        match declaration.prop.as_str() {
            "src" => src = Some(declaration),
            "font-family" | "font-weight" | "font-style" | "font-display" | "unicode-range" => {
                descriptors.insert(declaration.prop, declaration.value);
            }
            other => return Err(format!("unsupported @font-face descriptor: {other}")),
        }
    }

    let src = src.ok_or("@font-face without src")?;
    let (relative_url, url_span) = parse_src(source, &src)?;
    let url = format!(
        "/{}",
        relative_url
            .trim_start_matches("./")
            .trim_start_matches('/')
    );
    let text = format!(
        "{}{url}{}",
        &source[span.start..url_span.start],
        &source[url_span.end..span.end]
    );

    let family = descriptors
        .get("font-family")
        .ok_or("@font-face without font-family")?;
    let descriptor = |name: &str| {
        descriptors
            .get(name)
            .cloned()
            .unwrap_or_else(|| "normal".to_string())
    };
    Ok(FontFace {
        family: unquote(family).to_string(),
        weight: descriptor("font-weight"),
        style: descriptor("font-style"),
        url,
        has_unicode_range: descriptors.contains_key("unicode-range"),
        descriptors,
        text,
    })
}

/// Expects `url("…") format("woff2")`, returning the url and its span (with quotes).
fn parse_src<'a>(source: &'a str, src: &Declaration) -> Result<(&'a str, Range<usize>), String> {
    let error = || {
        format!(
            "unsupported src, expected url(…) format(\"woff2\"): {}",
            src.value
        )
    };
    let value = &source[src.span.clone()];
    let end = value.find(')').ok_or_else(error)?;
    let url = unquote(
        value
            .get(..end)
            .and_then(|v| v.strip_prefix("url("))
            .ok_or_else(error)?,
    );
    let is_plain = url
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b));
    if !is_plain || url.starts_with("//") || url.contains("..") {
        return Err(error());
    }
    let format = value[end + 1..].trim();
    if !["format(\"woff2\")", "format('woff2')"].contains(&format) {
        return Err(error());
    }
    let start = src.span.start + "url(".len();
    Ok((url, start..src.span.start + end))
}

impl FontFace {
    /// The `@font-face` for a subset of this font, inlined as a data url.
    pub fn subset_rule(&self, woff2_base64: &str, codepoints: &[u32]) -> Result<String, String> {
        let mut declarations = vec![
            "font-display:swap".to_string(),
            format!(
                "font-family:{}",
                minify_family(&format!("{}__subset", self.family))?
            ),
            "font-stretch:normal".to_string(),
            format!("font-style:{}", self.style),
            format!("font-weight:{}", minify_weight(&self.weight)),
            format!("src:url(data:font/woff2;base64,{woff2_base64}) format(\"woff2\")"),
        ];
        if let Some(range) = self.descriptors.get("unicode-range") {
            declarations.push(format!("unicode-range:{}", minify_unicode_range(range)));
        }
        let range = format!(
            "unicode-range:{}",
            minify_unicode_range(&unicode_range(codepoints))
        );
        if declarations.last() != Some(&range) {
            declarations.push(range);
        }
        Ok(format!("@font-face{{{}}}", declarations.join(";")))
    }

    /// Aliases the full font as `<family>__subset`, for variants a page doesn't use.
    pub fn unused_variant_rule(&self) -> String {
        format!(
            "@font-face{{font-family:{}__subset;font-stretch:normal;font-style:{};font-weight:{};src:url({}) format(\"woff2\")}}",
            self.family,
            self.style,
            minify_weight(&self.weight),
            self.url
        )
    }

    /// The original rule's (source text, minified text), optionally with an added unicode-range.
    pub fn fallback_rule(&self, codepoints: Option<&[u32]>) -> Result<(String, String), String> {
        let mut text = self.text.clone();
        let mut descriptors = self.descriptors.clone();
        if let Some(codepoints) = codepoints {
            let range = unicode_range(codepoints);
            let body_end = text
                .rfind('}')
                .map_or(0, |brace| text[..brace].trim_end().len());
            if !text[..body_end].ends_with(';') {
                return Err("expected @font-face declarations to end with `;`".to_string());
            }
            text.insert_str(body_end, &format!("\n  unicode-range: {range};"));
            descriptors.insert("unicode-range".to_string(), range);
        }
        descriptors.insert(
            "src".to_string(),
            format!("url({}) format(\"woff2\")", self.url),
        );

        let declarations = descriptors
            .iter()
            .map(|(prop, value)| {
                let value = match prop.as_str() {
                    "font-family" => minify_family(&self.family)?,
                    "font-weight" => minify_weight(value).to_string(),
                    "unicode-range" => minify_unicode_range(value),
                    _ => value.clone(),
                };
                Ok(format!("{prop}:{value}"))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok((text, format!("@font-face{{{}}}", declarations.join(";"))))
    }
}

/// Drops the quotes unless the name contains a CSS keyword ("Noto *Serif* JP").
fn minify_family(family: &str) -> Result<String, String> {
    const KEYWORDS: [&str; 8] = [
        "serif",
        "fantasy",
        "cursive",
        "monospace",
        "system-ui",
        "inherit",
        "initial",
        "unset",
    ];
    let is_simple = family.split(' ').all(|word| {
        word.starts_with(|c: char| c.is_ascii_alphabetic())
            && word
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    });
    if !is_simple {
        return Err(format!("unsupported font family name: {family}"));
    }
    let lowercase = family.to_lowercase();
    let needs_quotes =
        family.contains(' ') && KEYWORDS.iter().any(|keyword| lowercase.contains(keyword));
    Ok(if needs_quotes {
        format!("\"{family}\"")
    } else {
        family.to_string()
    })
}

fn minify_weight(weight: &str) -> &str {
    match weight {
        "normal" => "400",
        "bold" => "700",
        _ => weight,
    }
}

fn minify_unicode_range(value: &str) -> String {
    let ranges: Vec<String> = value
        .split(',')
        .map(|range| {
            let range = range.trim().to_lowercase();
            wildcard_range(&range).unwrap_or(range)
        })
        .collect();
    ranges.join(",")
}

/// `u+4e00-4eff` => `u+4e??`
fn wildcard_range(range: &str) -> Option<String> {
    let (start, end) = range.strip_prefix("u+")?.split_once('-')?;
    if start.len() != end.len() {
        return None;
    }
    let prefix = start
        .bytes()
        .zip(end.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let wildcards = start.len() - prefix;
    let is_full =
        start[prefix..].bytes().all(|b| b == b'0') && end[prefix..].bytes().all(|b| b == b'f');
    (is_full && wildcards < 6).then(|| format!("u+{}{}", &start[..prefix], "?".repeat(wildcards)))
}

/// Expects ascending codepoints.
fn unicode_range(codepoints: &[u32]) -> String {
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < codepoints.len() {
        let start = codepoints[i];
        while i + 1 < codepoints.len() && codepoints[i + 1] == codepoints[i] + 1 {
            i += 1;
        }
        let end = codepoints[i];
        ranges.push(if start == end {
            format!("U+{start:X}")
        } else {
            format!("U+{start:X}-{end:X}")
        });
        i += 1;
    }
    ranges.join(",")
}

/// A stylesheet whose `font-family` values get subset families put in front of the originals.
pub struct FontFamilyRewriter<'a> {
    source: &'a str,
    values: Vec<(Range<usize>, Vec<String>, bool)>,
}

impl<'a> FontFamilyRewriter<'a> {
    pub fn new(source: &'a str, nodes: &[Node]) -> Self {
        let mut values = Vec::new();
        collect_font_families(nodes, false, &mut values);
        Self { source, values }
    }

    /// Adds `<family>__subset` before each of `families`.
    ///
    /// Quoted names are never recognised as already added, so they pile up when
    /// this is called once per page. Redundant, but it is what subfont produced.
    pub fn add_subsets(&mut self, families: &[&str]) {
        for (_, value, changed) in &mut self.values {
            let mut i = 0;
            while i < value.len() {
                let name = unquote(&value[i]);
                let used = families
                    .iter()
                    .find(|family| family.eq_ignore_ascii_case(name));
                if let Some(family) = used {
                    let subset = format!("{family}__subset");
                    if !value.contains(&subset) {
                        value.insert(i, quote_if_necessary(subset));
                        *changed = true;
                        i += 1;
                    }
                }
                i += 1;
            }
        }
    }

    pub fn finish(self) -> String {
        let mut out = String::new();
        let mut at = 0;
        for (span, value, changed) in self.values {
            if changed {
                out.push_str(&self.source[at..span.start]);
                out.push_str(&value.join(", "));
                at = span.end;
            }
        }
        out.push_str(&self.source[at..]);
        out
    }
}

fn collect_font_families(
    nodes: &[Node],
    in_rule: bool,
    values: &mut Vec<(Range<usize>, Vec<String>, bool)>,
) {
    for node in nodes {
        match node {
            Node::Rule { children, .. } => collect_font_families(children, true, values),
            Node::AtRule { children, .. } => collect_font_families(children, false, values),
            Node::Declaration(declaration) if in_rule && declaration.prop == "font-family" => {
                values.push((
                    declaration.span.clone(),
                    split_by_commas(&declaration.value),
                    false,
                ));
            }
            Node::Declaration(_) => {}
        }
    }
}

fn quote_if_necessary(name: String) -> String {
    if name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        name
    } else {
        format!("'{name}'")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_unicode_ranges() {
        assert_eq!(
            unicode_range(&[0x20, 0x28, 0x29, 0x4e00]),
            "U+20,U+28-29,U+4E00"
        );
        assert_eq!(
            minify_unicode_range("U+4E00-4EFF, U+0020-00FF"),
            "u+4e??,u+0020-00ff"
        );
    }

    #[test]
    fn quotes_families_containing_keywords() {
        assert_eq!(minify_family("Noto Serif JP").unwrap(), "\"Noto Serif JP\"");
        assert_eq!(minify_family("Noto Sans").unwrap(), "Noto Sans");
        assert!(minify_family("1 Font").is_err());
    }

    #[test]
    fn adds_subset_families_outside_font_faces() {
        let source = "@font-face{font-family:A B}@media x{p{color:red;font-family:\"A B\",serif!important}}i{font-family:C}";
        let mut rewriter = FontFamilyRewriter::new(source, &parse(source).unwrap());
        rewriter.add_subsets(&["A B"]);
        assert_eq!(
            rewriter.finish(),
            "@font-face{font-family:A B}@media x{p{color:red;font-family:'A B__subset', \"A B\", serif!important}}i{font-family:C}"
        );
    }
}
