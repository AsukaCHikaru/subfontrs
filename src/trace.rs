//! Works out which text a page renders in which `@font-face`.
//!
//! A port of the parts of font-tracer and font-snapper one static site exercises.
//! Rather than one computed style per element, every property gets a list of
//! *hypothetical* values: one per combination of the media queries and pseudo
//! classes ("predicates") that could apply. Anything that would make the result
//! wrong if ignored (font-stretch, counters, …) is an error, not a guess.

use crate::css::{self, FontFace, Node as CssNode};
use ego_tree::{NodeId, NodeRef};
use scraper::{ElementRef, Html, Node, Selector};
use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

const XHTML: &str = "http://www.w3.org/1999/xhtml";
const SVG: &str = "http://www.w3.org/2000/svg";

/// Browser defaults of the traced properties
const DEFAULT_STYLESHEET: &str = include_str!("defaults.css");
const FIREFOX_STYLESHEET: &str = include_str!("defaults-firefox.css");

// ---------------------------------------------------------------------------
// Properties

#[derive(Clone, Copy, PartialEq)]
enum Prop {
    FontFamily,
    FontStyle,
    FontWeight,
    Content,
    Quotes,
    ListStyleType,
    Display,
    TextTransform,
    WhiteSpace,
}

/// The order determines the order of the generated `@font-face` rules
const PROPS: [Prop; 9] = [
    Prop::FontFamily,
    Prop::FontStyle,
    Prop::FontWeight,
    Prop::Content,
    Prop::Quotes,
    Prop::ListStyleType,
    Prop::Display,
    Prop::TextTransform,
    Prop::WhiteSpace,
];

impl Prop {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "font-family" => Self::FontFamily,
            "font-style" => Self::FontStyle,
            "font-weight" => Self::FontWeight,
            "content" => Self::Content,
            "quotes" => Self::Quotes,
            "list-style-type" => Self::ListStyleType,
            "display" => Self::Display,
            "text-transform" => Self::TextTransform,
            "white-space" => Self::WhiteSpace,
            _ => return None,
        })
    }

    fn initial(self) -> Option<Rc<str>> {
        let value = match self {
            Self::FontFamily => return None,
            Self::FontStyle | Self::FontWeight | Self::Content | Self::WhiteSpace => "normal",
            Self::Quotes => r#""«" "»" "‹" "›" "‘" "’" "'" "'" "\"" "\"""#,
            Self::ListStyleType | Self::TextTransform => "none",
            Self::Display => "inline",
        };
        Some(value.into())
    }

    fn is_inherited(self) -> bool {
        !matches!(self, Self::Content | Self::Display)
    }
}

// ---------------------------------------------------------------------------
// Predicates

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Truth {
    False,
    True,
    /// See `BOLDER`
    Other,
}

type Predicates = Vec<(u32, Truth)>;

/// font-tracer loses the predicates of values that go through `bolder` or
/// `lighter`, and leaves something that is neither true nor false. Modelled as a
/// predicate of its own since it affects how `::first-letter` is handled.
const BOLDER: u32 = 0;

fn lookup(predicates: &Predicates, id: u32) -> Option<Truth> {
    predicates
        .iter()
        .find(|(other, _)| *other == id)
        .map(|(_, truth)| *truth)
}

/// None if they contradict each other
fn combine(a: &Predicates, b: &Predicates) -> Option<Predicates> {
    let mut combined = a.clone();
    for &(id, truth) in b {
        match lookup(&combined, id) {
            None => combined.push((id, truth)),
            Some(existing) if existing != truth => return None,
            Some(_) => {}
        }
    }
    Some(combined)
}

/// Every non-empty subset of `varying`
fn permutations(varying: &[(u32, Truth)]) -> Vec<Predicates> {
    let Some((first, rest)) = varying.split_first() else {
        return vec![Vec::new()];
    };
    permutations(rest)
        .into_iter()
        .flat_map(|without| {
            let mut with = without.clone();
            with.push(*first);
            [without, with]
        })
        .collect()
}

/// Whether the hypothetical values cover every possible combination of their predicates
fn is_exhaustive(values: &[Hypothetical]) -> bool {
    let mut ids: Vec<u32> = values
        .iter()
        .flat_map(|v| v.predicates.iter().map(|p| p.0))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return true;
    }
    (0..1u32 << ids.len()).all(|bits| {
        values.iter().any(|value| {
            ids.iter().enumerate().all(|(i, &id)| {
                let expected = if bits >> i & 1 == 1 {
                    Truth::True
                } else {
                    Truth::False
                };
                lookup(&value.predicates, id).is_none_or(|truth| truth == expected)
            })
        })
    })
}

// ---------------------------------------------------------------------------
// Rules

struct Rule {
    selector: String,
    /// Without pseudo classes that depend on state, and without pseudo element
    matcher: Matcher,
    pseudo_element: Option<String>,
    has_state: bool,
    namespace: Option<&'static str>,
    specificity: [usize; 3],
    important: bool,
    value: Rc<str>,
    predicates: Predicates,
}

enum Matcher {
    Everything,
    Nothing,
    Selector(Selector),
}

impl Matcher {
    fn new(selector: &str) -> Self {
        if selector.is_empty() {
            return Self::Everything;
        }
        Selector::parse(selector).map_or(Self::Nothing, Self::Selector)
    }

    fn matches(&self, element: ElementRef) -> bool {
        match self {
            Self::Everything => true,
            Self::Nothing => false,
            Self::Selector(selector) => selector.matches(&element),
        }
    }
}

pub struct Stylesheets {
    rules: [Vec<Rule>; PROPS.len()],
    predicate_ids: HashMap<String, u32>,
    has_transitions: bool,
}

impl Stylesheets {
    /// `stylesheets` in document order
    pub fn new(stylesheets: &[&[CssNode]]) -> Result<Self, String> {
        let mut this = Self {
            rules: Default::default(),
            predicate_ids: HashMap::new(),
            has_transitions: false,
        };
        this.add(&css::parse(DEFAULT_STYLESHEET)?, Some(XHTML), &Vec::new())?;
        let firefox = vec![(this.predicate("browser:firefox"), Truth::True)];
        this.add(&css::parse(FIREFOX_STYLESHEET)?, None, &firefox)?;
        for stylesheet in stylesheets {
            this.add(stylesheet, None, &Vec::new())?;
        }
        let mut weights = this.rules[Prop::FontWeight as usize].iter();
        if this.has_transitions && weights.any(|rule| rule.has_state) {
            return Err("font-weight transitions are not supported".to_string());
        }
        for rules in &mut this.rules {
            // Highest priority first. The sort is stable, so reverse to let the last rule win.
            rules.reverse();
            rules.sort_by_key(|rule| Reverse((rule.important, rule.specificity)));
        }
        Ok(this)
    }

    fn predicate(&mut self, name: &str) -> u32 {
        let next = self.predicate_ids.len() as u32 + BOLDER + 1;
        *self.predicate_ids.entry(name.to_string()).or_insert(next)
    }

    fn add(
        &mut self,
        nodes: &[CssNode],
        namespace: Option<&'static str>,
        predicates: &Predicates,
    ) -> Result<(), String> {
        for node in nodes {
            match node {
                CssNode::Rule { selector, children } => {
                    self.add_rule(selector, children, namespace, predicates)?;
                }
                CssNode::AtRule {
                    name,
                    params,
                    children,
                    ..
                } => match name.as_str() {
                    "media" | "supports" => {
                        let id = self.predicate(&format!("{name}:{params}"));
                        let mut predicates = predicates.clone();
                        predicates.retain(|(other, _)| *other != id);
                        predicates.push((id, Truth::True));
                        self.add(children, namespace, &predicates)?;
                    }
                    "font-face" | "page" | "charset" | "property" => {}
                    "keyframes" if !animates_text(children) => {}
                    _ => return Err(format!("unsupported at-rule: @{name}")),
                },
                CssNode::Declaration(_) => {}
            }
        }
        Ok(())
    }

    fn add_rule(
        &mut self,
        selector_list: &str,
        children: &[CssNode],
        namespace: Option<&'static str>,
        predicates: &Predicates,
    ) -> Result<(), String> {
        for child in children {
            let CssNode::Declaration(declaration) = child else {
                return Err(format!("nested rules should be flattened: {selector_list}"));
            };
            self.has_transitions |= declaration.prop.starts_with("transition");
            let (props, value) = expand_shorthand(&declaration.prop, &declaration.value)?;
            for prop in props {
                if value.contains("var(") {
                    return Err(format!("var() is not supported in {}", declaration.prop));
                }
                // Splitting `:is(a, b)` in half is wrong, but it's what font-tracer does
                for selector in selector_list.split(',').filter(|s| !s.is_empty()) {
                    let stateless = strip_state_pseudo_classes(selector.trim());
                    let (matcher, pseudo_element) = split_pseudo_element(&stateless);
                    if matches!(
                        pseudo_element,
                        Some("first-line" | "placeholder" | "marker")
                    ) {
                        return Err(format!("unsupported pseudo element: {selector}"));
                    }
                    self.rules[prop as usize].push(Rule {
                        selector: selector.trim().to_string(),
                        matcher: Matcher::new(matcher),
                        pseudo_element: pseudo_element.map(str::to_string),
                        has_state: stateless != selector.trim(),
                        namespace,
                        specificity: specificity(selector),
                        important: declaration.important,
                        value: value.into(),
                        predicates: predicates.clone(),
                    });
                }
            }
        }
        // Interned up front, so that tracing doesn't need mutable access
        for selector in selector_list.split(',') {
            self.predicate(&state_predicate(selector.trim()));
        }
        Ok(())
    }
}

fn state_predicate(selector: &str) -> String {
    format!("state:{selector}")
}

fn animates_text(keyframes: &[CssNode]) -> bool {
    keyframes.iter().any(|node| match node {
        CssNode::Rule { children, .. } => animates_text(children),
        CssNode::Declaration(declaration) => {
            declaration.prop.starts_with("font") || Prop::from_name(&declaration.prop).is_some()
        }
        CssNode::AtRule { .. } => false,
    })
}

fn expand_shorthand<'a>(prop: &str, value: &'a str) -> Result<(Vec<Prop>, &'a str), String> {
    if let Some(prop) = Prop::from_name(prop) {
        return Ok((vec![prop], value));
    }
    let unsupported = || Err(format!("unsupported declaration: {prop}: {value}"));
    match prop {
        "font" if ["inherit", "initial", "unset"].contains(&value) => Ok((
            vec![Prop::FontFamily, Prop::FontStyle, Prop::FontWeight],
            value,
        )),
        "list-style" => {
            if value.contains(['"', '\'']) {
                return unsupported();
            }
            const TYPES: [&str; 16] = [
                "none",
                "disc",
                "circle",
                "square",
                "decimal",
                "decimal-leading-zero",
                "lower-roman",
                "upper-roman",
                "lower-greek",
                "lower-latin",
                "lower-alpha",
                "upper-latin",
                "upper-alpha",
                "armenian",
                "georgian",
                "hebrew",
            ];
            let list_style_type = value.split(' ').rfind(|word| TYPES.contains(word));
            Ok(match list_style_type {
                Some(list_style_type) => (vec![Prop::ListStyleType], list_style_type),
                None => (Vec::new(), value),
            })
        }
        "font"
        | "font-stretch"
        | "font-variation-settings"
        | "counter-reset"
        | "counter-set"
        | "counter-increment" => unsupported(),
        _ => Ok((Vec::new(), value)),
    }
}

/// Removes pseudo classes that depend on state, which are treated as predicates instead.
fn strip_state_pseudo_classes(selector: &str) -> String {
    const STATES: [&str; 21] = [
        "active",
        "any",
        "checked",
        "default",
        "empty",
        "enabled",
        "fullscreen",
        "focus",
        "hover",
        "indeterminate",
        "in-range",
        "invalid",
        "link",
        "optional",
        "out-of-range",
        "read-only",
        "read-write",
        "scope",
        "target",
        "valid",
        "visited",
    ];
    let state_length = |rest: &str| {
        let name = rest.strip_prefix(':')?;
        let state = STATES.iter().find(|state| {
            name.get(..state.len())
                .is_some_and(|found| found.eq_ignore_ascii_case(state))
        })?;
        Some(1 + state.len())
    };

    let mut out = String::new();
    let mut rest = selector;
    while let Some(c) = rest.chars().next() {
        let escaped = out.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1;
        let mut length = 0;
        while let Some(more) = state_length(&rest[length..]).filter(|_| !escaped) {
            length += more;
        }
        if length > 0 {
            if out.is_empty() || out.ends_with([' ', '>', '+', '~', '/']) {
                out.push('*');
            }
            rest = &rest[length..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

fn split_pseudo_element(selector: &str) -> (&str, Option<&'static str>) {
    const PSEUDO_ELEMENTS: [&str; 6] = [
        "before",
        "after",
        "first-letter",
        "first-line",
        "placeholder",
        "marker",
    ];
    for name in PSEUDO_ELEMENTS {
        let Some(colon) = selector.len().checked_sub(name.len() + 1) else {
            continue;
        };
        let is_match = selector
            .get(colon..)
            .and_then(|end| end.strip_prefix(':'))
            .is_some_and(|end| end.eq_ignore_ascii_case(name));
        if is_match {
            let rest = &selector[..colon];
            return (rest.strip_suffix(':').unwrap_or(rest), Some(name));
        }
    }
    (selector, None)
}

/// (ids, classes, elements), counted the way the `specificity` package does.
fn specificity(selector: &str) -> [usize; 3] {
    let mut text: Vec<u8> = selector.bytes().collect();

    /// Blanks out and counts everything `find` recognises (it returns a length).
    fn take(text: &mut [u8], find: impl Fn(&[u8]) -> Option<usize>) -> usize {
        let (mut count, mut at) = (0, 0);
        while at < text.len() {
            match find(&text[at..]) {
                Some(length) => {
                    text[at..at + length].fill(b' ');
                    count += 1;
                    at += length;
                }
                None => at += 1,
            }
        }
        count
    }
    let is_end = |b: u8| b.is_ascii_whitespace() || b"+>~.[:".contains(&b);
    let run = |text: &[u8], extra: &[u8]| {
        text.iter()
            .take_while(|&&b| !is_end(b) && !extra.contains(&b))
            .count()
    };
    let prefixed = |text: &[u8], prefix: &[u8], extra: &[u8]| {
        let length = run(text.strip_prefix(prefix)?, extra);
        (length > 0).then_some(prefix.len() + length)
    };
    let is_functional = |text: &[u8]| {
        [&b":not"[..], b":global", b":local"]
            .iter()
            .any(|name| text.starts_with(name))
    };

    let mut i = 0;
    while i < text.len() {
        if text[i] == b'\\' {
            let end = text.len().min(i + 2);
            text[i..end].fill(b'A');
        }
        i += 1;
    }

    let mut classes = take(&mut text, |t| {
        let length = t.strip_prefix(b"[")?.iter().position(|&b| b == b']')?;
        (length > 0).then_some(length + 2)
    });
    let ids = take(&mut text, |t| prefixed(t, b"#", b"#)"));
    classes += take(&mut text, |t| prefixed(t, b".", b")"));
    let mut elements = take(&mut text, |t| {
        prefixed(t, b"::", b"").or_else(|| {
            [&b":first-line"[..], b":first-letter", b":before", b":after"]
                .iter()
                .find(|name| {
                    t.get(..name.len())
                        .is_some_and(|t| t.eq_ignore_ascii_case(name))
                })
                .map(|name| name.len())
        })
    });
    classes += take(&mut text, |t| {
        if is_functional(t) {
            return None;
        }
        let name = t.strip_prefix(b":")?;
        let length = name
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || b"_-".contains(b))
            .count();
        let arguments = name.get(length..)?.strip_prefix(b"(")?;
        let close = arguments.iter().position(|&b| b == b')')?;
        (length > 0).then_some(1 + length + 1 + close + 1)
    });
    classes += take(&mut text, |t| {
        if is_functional(t) {
            None
        } else {
            prefixed(t, b":", b"")
        }
    });

    let cleaned = String::from_utf8_lossy(&text)
        .replace(":not", " ")
        .replace(":local", " ")
        .replace(":global", " ")
        .replace(['*', '#', '.', '(', ')'], " ");
    elements += take(&mut cleaned.into_bytes(), |t| {
        Some(run(t, b"")).filter(|&length| length > 0)
    });
    [ids, classes, elements]
}

// ---------------------------------------------------------------------------
// Computed styles

#[derive(Clone)]
struct Hypothetical {
    value: Option<Rc<str>>,
    predicates: Predicates,
}

#[derive(Clone)]
struct HypotheticalText {
    value: String,
    predicates: Predicates,
    is_list_indicator: bool,
}

type Values = Rc<Vec<Hypothetical>>;

#[derive(Clone)]
struct Style {
    props: [Values; PROPS.len()],
    text: Vec<HypotheticalText>,
}

impl Style {
    fn get(&self, prop: Prop) -> &Values {
        &self.props[prop as usize]
    }
}

/// What a property is being resolved for
#[derive(Clone, Copy)]
struct Target<'a> {
    element: ElementRef<'a>,
    pseudo_element: Option<&'static str>,
    /// Overrides what the DOM parent would provide
    parent: Option<&'a Style>,
}

struct Tracer<'a> {
    stylesheets: &'a Stylesheets,
    inline_styles: HashMap<NodeId, Vec<(Prop, Rc<str>, bool)>>,
    cache: RefCell<HashMap<(NodeId, usize, Predicates), Values>>,
    found_pseudo_element: Cell<bool>,
    /// Possible numbers of the next list item, per nesting level
    list_item_numbers: Vec<Vec<u32>>,
    styles: Vec<Style>,
}

/// A declaration that may apply, from either a stylesheet or a style attribute
enum Candidate<'a> {
    Rule(&'a Rule),
    Inline(&'a Rc<str>),
}

impl<'a> Tracer<'a> {
    fn candidates(&self, element: ElementRef, prop: Prop) -> Vec<Candidate<'_>> {
        let rules = &self.stylesheets.rules[prop as usize];
        let mut inline = self
            .inline_styles
            .get(&element.id())
            .into_iter()
            .flatten()
            .filter(|(other, ..)| *other == prop)
            .peekable();
        let mut candidates = Vec::with_capacity(rules.len());
        for rule in rules {
            while let Some((_, value, _)) =
                inline.next_if(|(_, _, important)| *important || !rule.important)
            {
                candidates.push(Candidate::Inline(value));
            }
            candidates.push(Candidate::Rule(rule));
        }
        candidates.extend(inline.map(|(_, value, _)| Candidate::Inline(value)));
        candidates
    }

    fn inherited(&self, target: Target, prop: Prop, predicates: &Predicates) -> Values {
        if let Some(parent) = target.parent {
            return parent.get(prop).clone();
        }
        let Some(element) = target.element.parent().and_then(ElementRef::wrap) else {
            return Rc::new(vec![Hypothetical {
                value: prop.initial(),
                predicates: predicates.clone(),
            }]);
        };
        let key = (element.id(), prop as usize, predicates.clone());
        if let Some(values) = self.cache.borrow().get(&key) {
            return values.clone();
        }
        let target = Target {
            element,
            pseudo_element: None,
            parent: None,
        };
        let values = self.resolve(target, prop, 0, predicates);
        self.cache.borrow_mut().insert(key, values.clone());
        values
    }

    /// All values `prop` may have, given `predicates` and ignoring the first
    /// `skip` candidates.
    fn resolve(&self, target: Target, prop: Prop, skip: usize, predicates: &Predicates) -> Values {
        // Candidates that are ruled out early don't count towards `skip`
        let mut index = 0;
        let no_predicates = Vec::new();
        for candidate in self.candidates(target.element, prop) {
            if index < skip {
                index += 1;
                continue;
            }
            let (declared, own_predicates, state) = match candidate {
                Candidate::Inline(_) if !prop.is_inherited() && target.pseudo_element.is_some() => {
                    continue;
                }
                Candidate::Inline(value) => (value, &no_predicates, None),
                Candidate::Rule(rule) => {
                    let is_ruled_out = rule.predicates.iter().any(|&(id, truth)| {
                        lookup(predicates, id)
                            .is_some_and(|assumed| assumed != Truth::Other && assumed != truth)
                    });
                    let is_other_pseudo_element = rule.pseudo_element.is_some()
                        && rule.pseudo_element.as_deref() != target.pseudo_element;
                    let is_elements_own = !prop.is_inherited()
                        && rule.pseudo_element.is_none()
                        && target.pseudo_element.is_some();
                    if is_ruled_out || is_other_pseudo_element || is_elements_own {
                        continue;
                    }
                    let in_namespace = rule
                        .namespace
                        .is_none_or(|namespace| *target.element.value().name.ns == *namespace);
                    let matches = matches!(rule.matcher, Matcher::Everything)
                        || in_namespace && rule.matcher.matches(target.element);
                    if !matches {
                        index += 1;
                        continue;
                    }
                    if rule.pseudo_element.is_some() {
                        self.found_pseudo_element.set(true);
                    }
                    let state = rule
                        .has_state
                        .then(|| self.stylesheets.predicate_ids[&state_predicate(&rule.selector)]);
                    (&rule.value, &rule.predicates, state)
                }
            };

            let is_pseudo_rule =
                matches!(candidate, Candidate::Rule(rule) if rule.pseudo_element.is_some());
            let values = self.declared_values(target, prop, declared, is_pseudo_rule, predicates);
            let mut varying = own_predicates.clone();
            varying.extend(state.map(|id| (id, Truth::True)));
            if varying.is_empty() {
                return values;
            }

            let mut multiplied = Vec::new();
            for permutation in permutations(&varying) {
                if permutation.is_empty() {
                    continue;
                }
                let applies = combine(predicates, &permutation).filter(|combined| {
                    own_predicates
                        .iter()
                        .all(|&(id, truth)| lookup(combined, id) == Some(truth))
                });
                if let Some(applies) = applies {
                    multiplied.extend(values.iter().map(|value| Hypothetical {
                        value: value.value.clone(),
                        predicates: applies.clone(),
                    }));
                }
                let negated = permutation
                    .iter()
                    .map(|&(id, truth)| {
                        (
                            id,
                            if truth == Truth::True {
                                Truth::False
                            } else {
                                Truth::True
                            },
                        )
                    })
                    .collect();
                if let Some(otherwise) = combine(predicates, &negated) {
                    multiplied.extend(
                        self.resolve(target, prop, index + 1, &otherwise)
                            .iter()
                            .cloned(),
                    );
                }
            }
            return Rc::new(multiplied);
        }

        let name = target.element.value().name();
        if ["button", "input", "option", "textarea"].contains(&name) {
            return Rc::new(vec![Hypothetical {
                value: prop.initial(),
                predicates: predicates.clone(),
            }]);
        }
        self.inherited(target, prop, predicates)
    }

    fn declared_values(
        &self,
        target: Target,
        prop: Prop,
        declared: &Rc<str>,
        is_pseudo_rule: bool,
        predicates: &Predicates,
    ) -> Values {
        let value = match &**declared {
            "inherit" | "unset" => return self.inherited(target, prop, predicates),
            "lighter" | "bolder" if prop == Prop::FontWeight => {
                let relative = self
                    .inherited(target, prop, predicates)
                    .iter()
                    .map(|inherited| Hypothetical {
                        value: inherited
                            .value
                            .as_ref()
                            .map(|value| format!("{value}+{declared}").into()),
                        predicates: vec![(BOLDER, Truth::Other)],
                    })
                    .collect();
                return Rc::new(relative);
            }
            "initial" => prop.initial(),
            // Only applies to pseudo elements
            _ if prop == Prop::Content && !is_pseudo_rule => None,
            _ => Some(declared.clone()),
        };
        Rc::new(vec![Hypothetical {
            value,
            predicates: predicates.clone(),
        }])
    }

    fn style(&self, target: Target) -> Option<Style> {
        self.found_pseudo_element.set(false);
        let props = PROPS.map(|prop| self.resolve(target, prop, 0, &Vec::new()));
        if target.pseudo_element.is_some() && !self.found_pseudo_element.get() {
            return None;
        }
        Some(Style {
            props,
            text: Vec::new(),
        })
    }

    // -----------------------------------------------------------------------
    // Walking the page

    fn add_list_indicators(&self, style: &mut Style) -> Result<(), String> {
        let numbers = self.list_item_numbers.last().expect("never empty");
        for display in style.get(Prop::Display).clone().iter() {
            if !is_list_item(display) {
                continue;
            }
            for list_style_type in style.get(Prop::ListStyleType).clone().iter() {
                let Some(predicates) = combine(&display.predicates, &list_style_type.predicates)
                else {
                    continue;
                };
                let value = match list_style_type.value.as_deref().unwrap_or_default() {
                    "decimal" => numbers.iter().map(|number| format!("{number}.")).collect(),
                    "disc" => "•.".repeat(numbers.len()),
                    "none" => ".".repeat(numbers.len()),
                    "circle" | "square" => String::new(),
                    other => return Err(format!("unsupported list-style-type: {other}")),
                };
                style.text.push(HypotheticalText {
                    value,
                    predicates,
                    is_list_indicator: true,
                });
            }
        }
        Ok(())
    }

    fn count_list_item(&mut self, style: &Style) {
        let displays = style.get(Prop::Display);
        let list_items = displays
            .iter()
            .filter(|display| is_list_item(display))
            .count();
        if list_items == 0 {
            return;
        }
        let numbers = self.list_item_numbers.last_mut().expect("never empty");
        let incremented: Vec<u32> = numbers.iter().map(|number| number + 1).collect();
        if list_items == displays.len() {
            *numbers = incremented;
        } else {
            for number in incremented {
                if !numbers.contains(&number) {
                    numbers.push(number);
                }
            }
        }
    }

    fn pseudo_element(
        &mut self,
        element: ElementRef,
        name: &'static str,
    ) -> Result<Option<Style>, String> {
        let target = Target {
            element,
            pseudo_element: Some(name),
            parent: None,
        };
        let Some(mut style) = self.style(target) else {
            return Ok(None);
        };
        self.add_list_indicators(&mut style)?;
        // Generated content replaces the indicators, they only matter for the marker
        style.text.clear();
        for content in style.get(Prop::Content).clone().iter() {
            let content_value = content.value.as_deref().unwrap_or_default();
            for (value, predicates) in generated_text(content_value, style.get(Prop::Quotes))? {
                if let Some(predicates) = combine(&predicates, &content.predicates) {
                    style.text.push(HypotheticalText {
                        value,
                        predicates,
                        is_list_indicator: false,
                    });
                }
            }
        }
        self.count_list_item(&style);
        style.text.retain(|text| !text.value.is_empty());
        Ok(Some(style).filter(|style| !style.text.is_empty()))
    }

    /// Collects the styles of everything below `node`, and returns its own text
    /// if it's a text node (None represents a <br>).
    fn walk(&mut self, node: NodeRef<Node>) -> Result<Option<Option<String>>, String> {
        match node.value() {
            Node::Text(text) => {
                let parent = node
                    .parent()
                    .and_then(ElementRef::wrap)
                    .map(|parent| parent.value());
                let is_rendered = parent.is_none_or(|parent| {
                    *parent.name.ns != *SVG
                        || ["text", "tspan", "textPath"].contains(&parent.name())
                });
                Ok(is_rendered.then(|| Some(text.replace('\u{ad}', "-"))))
            }
            Node::Comment(comment) if comment.trim_start().starts_with("[if") => {
                Err("conditional comments are not supported".to_string())
            }
            Node::Element(element) => match element.name() {
                "head" | "style" | "script" => Ok(None),
                "br" => Ok(Some(None)),
                "input" | "noscript" | "template" => {
                    Err(format!("<{}> is not supported", element.name()))
                }
                _ => {
                    self.walk_element(ElementRef::wrap(node).expect("is an element"))?;
                    Ok(None)
                }
            },
            _ => Ok(None),
        }
    }

    fn walk_element(&mut self, element: ElementRef) -> Result<(), String> {
        let target = Target {
            element,
            pseudo_element: None,
            parent: None,
        };
        let base = self
            .style(target)
            .expect("only pseudo elements can be missing");
        let mut own = base.clone();
        self.add_list_indicators(&mut own)?;
        self.count_list_item(&own);
        self.styles.push(own);

        self.list_item_numbers.push(vec![1]);
        let before = self.pseudo_element(element, "before")?;
        let after = self.pseudo_element(element, "after")?;

        let mut text_nodes = Vec::new();
        for child in element.children() {
            text_nodes.extend(self.walk(child)?);
        }
        let mut texts = Vec::new();
        for white_space in base.get(Prop::WhiteSpace).iter() {
            let is_preformatted = white_space.value.as_deref().is_some_and(|value| {
                value
                    .get(..3)
                    .is_some_and(|start| start.eq_ignore_ascii_case("pre"))
            });
            let value: String = text_nodes
                .iter()
                .map(|text| match text {
                    None => "\n".to_string(),
                    Some(text) if is_preformatted => text.clone(),
                    Some(text) => text.replace('\n', " "),
                })
                .collect();
            if value.is_empty() {
                continue;
            }
            let mut style = base.clone();
            style.text.push(HypotheticalText {
                value,
                predicates: white_space.predicates.clone(),
                is_list_indicator: false,
            });
            self.add_list_indicators(&mut style)?;
            texts.push(style);
        }

        let mut sections = [Vec::from_iter(before), texts, Vec::from_iter(after)];
        self.take_first_letter(element, &mut sections);
        self.styles.extend(sections.into_iter().flatten());
        self.list_item_numbers.pop();
        Ok(())
    }

    /// Splits off the first letter if there's a `::first-letter` rule. Only
    /// recognises ASCII letters, like the original.
    fn take_first_letter(&self, element: ElementRef, sections: &mut [Vec<Style>; 3]) {
        let mut first_letters = Vec::new();
        let mut is_aligned = true;
        for section in sections.iter_mut() {
            let mut is_any_exhaustive = false;
            let mut is_done = true;
            for style in section.iter_mut() {
                let target = Target {
                    element,
                    pseudo_element: Some("first-letter"),
                    parent: Some(style),
                };
                let Some(mut letter_style) = self.style(target) else {
                    return;
                };
                let text: Vec<Hypothetical> = style
                    .text
                    .iter()
                    .map(|text| Hypothetical {
                        value: None,
                        predicates: text.predicates.clone(),
                    })
                    .collect();
                is_any_exhaustive |=
                    is_exhaustive(&text) && style.props.iter().all(|values| is_exhaustive(values));

                for text in &mut style.text {
                    let length = first_letter_length(&text.value);
                    if length == 0 {
                        is_done = false;
                        continue;
                    }
                    letter_style.text = vec![HypotheticalText {
                        value: text.value[..length].to_string(),
                        predicates: text.predicates.clone(),
                        is_list_indicator: false,
                    }];
                    if is_aligned {
                        text.value.drain(..length);
                    }
                }
                if !letter_style.text.is_empty() {
                    first_letters.push(letter_style);
                }
            }
            if is_any_exhaustive && is_done {
                break;
            }
            is_aligned &= is_done;
        }
        // The first section that would have been rendered
        let first = usize::from(sections[0].is_empty());
        sections[first].splice(0..0, first_letters);
    }
}

fn is_list_item(display: &Hypothetical) -> bool {
    display
        .value
        .as_deref()
        .is_some_and(|value| value.split(' ').any(|word| word == "list-item"))
}

/// Length of the match of /^(\s*"?\s*\w|\s*"\s*\w?)/
fn first_letter_length(text: &str) -> usize {
    let skip_space = |at: usize| {
        let rest = &text[at..];
        text.len()
            - rest
                .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                .len()
    };
    let mut at = skip_space(0);
    let has_quote = text[at..].starts_with('"');
    if has_quote {
        at = skip_space(at + 1);
    }
    let has_letter = text[at..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
    if has_letter {
        at + 1
    } else if has_quote {
        at
    } else {
        0
    }
}

/// The possible texts for a `content` value
fn generated_text(
    content: &str,
    quotes: &[Hypothetical],
) -> Result<Vec<(String, Predicates)>, String> {
    let unquoted = css::unquote(content);
    if unquoted.len() < content.len() && !unquoted.contains(['"', '\'', '\\']) {
        return Ok(vec![(unquoted.to_string(), Vec::new())]);
    }
    let parity = match content {
        "" | "normal" | "none" => return Ok(Vec::new()),
        "open-quote" => 0,
        "close-quote" => 1,
        _ => return Err(format!("unsupported content: {content}")),
    };
    quotes
        .iter()
        .map(|quotes| {
            let value = quotes.value.as_deref().unwrap_or("none");
            if value == "none" {
                return Ok((String::new(), quotes.predicates.clone()));
            }
            let marks: Vec<&str> = value.split(' ').collect();
            if marks
                .iter()
                .any(|mark| css::unquote(mark).len() == mark.len())
            {
                return Err(format!("unsupported quotes: {value}"));
            }
            let text = marks
                .iter()
                .skip(parity)
                .step_by(2)
                .map(|mark| css::unquote(mark).trim_start_matches('\\'))
                .collect();
            Ok((text, quotes.predicates.clone()))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Matching text to fonts

pub struct FontUsage {
    /// Index into the font faces
    pub face: usize,
    pub characters: BTreeSet<char>,
}

/// Which characters are rendered in which font, in order of first use.
pub fn trace(
    document: &Html,
    stylesheets: &Stylesheets,
    faces: &[FontFace],
) -> Result<Vec<FontUsage>, String> {
    let mut inline_styles = HashMap::new();
    for element in document.root_element().descendent_elements() {
        if let Some(style) = element.attr("style") {
            inline_styles.insert(element.id(), parse_inline_style(style)?);
        }
        let is_styled_svg = *element.value().name.ns == *SVG
            && element
                .value()
                .attrs()
                .any(|(name, _)| Prop::from_name(name).is_some());
        if is_styled_svg {
            return Err("SVG presentation attributes are not supported".to_string());
        }
    }

    let mut tracer = Tracer {
        stylesheets,
        inline_styles,
        cache: RefCell::default(),
        found_pseudo_element: Cell::new(false),
        list_item_numbers: vec![vec![1]],
        styles: Vec::new(),
    };
    tracer.walk(*document.root_element())?;

    let mut usages: Vec<FontUsage> = Vec::new();
    let mut matched: HashMap<[Option<Rc<str>>; 3], Vec<usize>> = HashMap::new();
    for style in &tracer.styles {
        let mut error = None;
        for_each_permutation(style, &mut |values, text| {
            let value = |prop: Prop| values[prop as usize].clone();
            if value(Prop::Display).is_some_and(|display| display.eq_ignore_ascii_case("none")) {
                return;
            }
            let transform = value(Prop::TextTransform).unwrap_or_else(|| "none".into());
            let text = match transform.to_lowercase().as_str() {
                _ if text.is_list_indicator => text.value.clone(),
                "uppercase" => text.value.to_uppercase(),
                "lowercase" => text.value.to_lowercase(),
                "none" => text.value.clone(),
                other => {
                    error = Some(format!("unsupported text-transform: {other}"));
                    return;
                }
            };
            let font = [Prop::FontFamily, Prop::FontStyle, Prop::FontWeight].map(value);
            let used = matched
                .entry(font.clone())
                .or_insert_with(|| match_faces(&font, faces));
            for &face in used.iter() {
                let known = usages.iter().position(|usage| usage.face == face);
                let index = known.unwrap_or_else(|| {
                    usages.push(FontUsage {
                        face,
                        characters: BTreeSet::new(),
                    });
                    usages.len() - 1
                });
                usages[index].characters.extend(text.chars());
            }
        });
        if let Some(error) = error {
            return Err(error);
        }
    }
    Ok(usages)
}

fn parse_inline_style(style: &str) -> Result<Vec<(Prop, Rc<str>, bool)>, String> {
    let nodes = css::parse(style)?;
    let mut declarations = Vec::new();
    for node in &nodes {
        let CssNode::Declaration(declaration) = node else {
            return Err(format!("unsupported style attribute: {style}"));
        };
        let (props, value) = expand_shorthand(&declaration.prop, &declaration.value)?;
        declarations.extend(
            props
                .into_iter()
                .map(|prop| (prop, value.into(), declaration.important)),
        );
    }
    Ok(declarations)
}

/// Calls `visit` with every combination of values whose predicates don't contradict.
fn for_each_permutation(
    style: &Style,
    visit: &mut impl FnMut(&[Option<Rc<str>>], &HypotheticalText),
) {
    fn recurse(
        style: &Style,
        values: &mut Vec<Option<Rc<str>>>,
        assumed: &Predicates,
        visit: &mut impl FnMut(&[Option<Rc<str>>], &HypotheticalText),
    ) {
        let merge = |predicates: &Predicates| {
            let mut merged = assumed.clone();
            for &(id, truth) in predicates {
                match lookup(assumed, id) {
                    None => merged.push((id, truth)),
                    Some(other) if other != truth => return None,
                    Some(_) => {}
                }
            }
            Some(merged)
        };
        let Some(candidates) = style.props.get(values.len()) else {
            for text in style.text.iter().filter(|text| !text.value.is_empty()) {
                if merge(&text.predicates).is_some() {
                    visit(values, text);
                }
            }
            return;
        };
        for candidate in candidates.iter() {
            if let Some(merged) = merge(&candidate.predicates) {
                values.push(candidate.value.clone());
                recurse(style, values, &merged, visit);
                values.pop();
            }
        }
    }
    if style.text.iter().any(|text| !text.value.is_empty()) {
        recurse(style, &mut Vec::new(), &Vec::new(), visit);
    }
}

/// One face per family in the stack that we have a font for: any of them may be
/// used, depending on which characters the others support.
fn match_faces([family, style, weight]: &[Option<Rc<str>>; 3], faces: &[FontFace]) -> Vec<usize> {
    let Some(stack) = family else {
        return Vec::new();
    };
    css::parse_font_family(stack)
        .iter()
        .filter_map(|family| {
            let candidates: Vec<usize> = (0..faces.len())
                .filter(|&i| faces[i].family.eq_ignore_ascii_case(family))
                .collect();
            match_face(
                &candidates,
                style.as_deref().unwrap_or("normal"),
                weight.as_deref().unwrap_or("normal"),
                faces,
            )
        })
        .collect()
}

/// https://www.w3.org/TR/css-fonts-3/#font-style-matching
fn match_face(
    candidates: &[usize],
    style: &str,
    weight: &str,
    faces: &[FontFace],
) -> Option<usize> {
    let style_order = match style.to_lowercase().as_str() {
        "italic" => ["italic", "oblique", "normal"],
        oblique if oblique.starts_with("oblique") => ["oblique", "italic", "normal"],
        _ => ["normal", "oblique", "italic"],
    };
    let candidates: Vec<usize> = style_order
        .iter()
        .map(|style| {
            candidates
                .iter()
                .copied()
                .filter(|&i| faces[i].style == *style)
                .collect()
        })
        .find(|matches: &Vec<usize>| !matches.is_empty())?;

    let mut available: Vec<u32> = candidates
        .iter()
        .filter_map(|&i| parse_weight(&faces[i].weight))
        .collect();
    available.sort_unstable();

    // e.g. `400+bolder`
    let mut parts = weight.split('+');
    let mut resolved = closest_weight(parse_weight(parts.next()?)?, &available)?;
    for part in parts {
        let index = available.iter().position(|&weight| weight == resolved)?;
        let next = if part == "lighter" {
            index.checked_sub(1)
        } else {
            Some(index + 1)
        };
        resolved = next
            .and_then(|next| available.get(next))
            .copied()
            .unwrap_or(resolved);
    }
    candidates
        .into_iter()
        .find(|&i| parse_weight(&faces[i].weight) == Some(resolved))
}

fn parse_weight(weight: &str) -> Option<u32> {
    match weight.to_lowercase().as_str() {
        "normal" => Some(400),
        "bold" => Some(700),
        number => number.parse().ok(),
    }
}

fn closest_weight(desired: u32, available: &[u32]) -> Option<u32> {
    let is_available = |weight: u32| available.contains(&weight);
    match desired {
        _ if is_available(desired) => return Some(desired),
        400 if is_available(500) => return Some(500),
        500 if is_available(400) => return Some(400),
        _ => {}
    }
    let above = available
        .iter()
        .copied()
        .filter(|&weight| weight > desired)
        .min();
    let below = available
        .iter()
        .copied()
        .filter(|&weight| weight < desired)
        .max();
    match desired {
        501.. => above.or(below),
        ..=399 => below.or(above),
        _ => above.filter(|&weight| weight <= 500).or(below).or(above),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FACES: &str = "
        @font-face{font-family:A;font-weight:400;src:url(/a.woff2) format('woff2');}
        @font-face{font-family:A;font-weight:700;src:url(/b.woff2) format('woff2');}
        @font-face{font-family:B;src:url(/c.woff2) format('woff2');}";

    /// Url and characters of each used font
    fn usages(css: &str, body: &str) -> Vec<(String, String)> {
        try_usages(css, body).unwrap()
    }

    fn try_usages(css: &str, body: &str) -> Result<Vec<(String, String)>, String> {
        let faces = css::parse_font_faces(FACES)?;
        let nodes = css::parse(css)?;
        let document = Html::parse_document(body);
        let usages = trace(&document, &Stylesheets::new(&[&nodes])?, &faces)?;
        Ok(usages
            .into_iter()
            .map(|usage| {
                (
                    faces[usage.face].url.clone(),
                    usage.characters.into_iter().collect(),
                )
            })
            .collect())
    }

    fn expected(usages: &[(&str, &str)]) -> Vec<(String, String)> {
        usages
            .iter()
            .map(|(url, text)| (url.to_string(), text.to_string()))
            .collect()
    }

    #[test]
    fn follows_the_cascade() {
        let css = "p{font-family:A}p b{font-weight:bolder}.x{font-family:B}";
        let body = "<p>ab<b>cd</b></p><p class=x style='font-family:A'>e</p><p class=x>f</p>";
        assert_eq!(
            usages(css, body),
            expected(&[("/b.woff2", "cd"), ("/a.woff2", "abe"), ("/c.woff2", "f")])
        );
    }

    #[test]
    fn considers_media_queries_and_states() {
        let css = "p{font-family:A}@media (x){p{font-family:B}}p:hover{font-weight:700}";
        let mut found = usages(css, "<p>a</p>");
        found.sort();
        assert_eq!(
            found,
            expected(&[("/a.woff2", "a"), ("/b.woff2", "a"), ("/c.woff2", "a")])
        );
    }

    #[test]
    fn includes_generated_content_and_list_numbers() {
        let css = "ol{font-family:A}p{font-family:B}p:before{content:\"“\"}";
        assert_eq!(
            usages(css, "<ol><li>x</li><li>y</li></ol><p>z</p>"),
            expected(&[("/a.woff2", ".12xy"), ("/c.woff2", "z“")])
        );
    }

    #[test]
    fn skips_hidden_text_and_applies_transforms() {
        let css = "body{font-family:A;text-transform:uppercase}i{display:none}";
        assert_eq!(
            usages(css, "<body>a<i>b</i>"),
            expected(&[("/a.woff2", "A")])
        );
    }

    #[test]
    fn rejects_what_it_cannot_trace() {
        for css in [
            "p{font-family:var(--x)}",
            "p{font:12px A}",
            "p{counter-reset:x}",
        ] {
            assert!(try_usages(css, "<p>a</p>").is_err(), "{css}");
        }
    }

    #[test]
    fn counts_specificity() {
        assert_eq!(specificity("#a .b>c:first-child::before"), [1, 2, 2]);
        assert_eq!(specificity("p:not(.a) *"), [0, 1, 1]);
    }
}
