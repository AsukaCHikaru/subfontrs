//! Subsets the fonts of prerendered pages to the characters they use.
//!
//! Replaces `subfont <page> --in-place --root <root>`, limited to what one site
//! needs. The output is meant to stay byte for byte identical to subfont 7.2.1.
//!
//! For every page this
//! 1. finds out which characters are rendered in which `@font-face`,
//! 2. writes the font subsets to `subfont/fonts-<hash>.css`,
//! 3. moves the full fonts to `subfont/fallback-<hash>.css`, loaded lazily,
//! 4. adds the subset fonts to the `font-family` values in the page's stylesheets.

mod css;
mod html;
mod native;
mod trace;

use base64::prelude::{Engine, BASE64_STANDARD};
use css::{FontFace, FontFamilyRewriter};
use ego_tree::NodeId;
use md5::{Digest, Md5};
use scraper::{ElementRef, Html};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use std::{env, fs, process, thread};
use trace::{FontUsage, Stylesheets};

struct Page {
    path: PathBuf,
    document: Html,
    /// Stylesheet links with their root-relative url, in document order
    stylesheets: Vec<(NodeId, String)>,
    /// Font preload links with their root-relative url
    font_preloads: Vec<(NodeId, String)>,
}

struct Font {
    sfnt: Vec<u8>,
    character_set: Vec<u32>,
}

/// The files generated for one page, and the font families it has subsets for.
struct Output {
    files: Vec<(PathBuf, String)>,
    families: Vec<String>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("subfontrs: {error}");
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let started = Instant::now();
    let mut args = env::args_os().skip(1);
    let root = PathBuf::from(
        args.next()
            .ok_or("usage: subfontrs <root> <page.html>...")?,
    );
    let paths: Vec<PathBuf> = args.map(PathBuf::from).collect();

    // Everything is computed before anything is written, so failing leaves the build intact
    let sheets = Sheets::load(&root, &paths)?;
    let outputs = parallel(&paths, |path| {
        process_page(&root, path, &sheets).map_err(|error| format!("{}: {error}", path.display()))
    })?;

    let mut files: BTreeMap<PathBuf, String> = BTreeMap::new();
    for (url, source) in &sheets.sources {
        if *url == sheets.font_face_url {
            continue;
        }
        let mut rewriter = FontFamilyRewriter::new(source, &css::parse(source)?);
        for output in &outputs {
            let families: Vec<&str> = output.families.iter().map(String::as_str).collect();
            rewriter.add_subsets(&families);
        }
        files.insert(resolve(&root, url), rewriter.finish());
    }
    files.extend(outputs.into_iter().flat_map(|output| output.files));

    fs::create_dir_all(root.join("subfont")).map_err(|error| error.to_string())?;
    for (path, content) in &files {
        fs::write(path, content).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    println!(
        "Subset the fonts of {} pages in {:.2?}",
        paths.len(),
        started.elapsed()
    );
    Ok(())
}

/// Maps `items` on all cores, keeping their order.
fn parallel<T: Sync, R: Send>(
    items: &[T],
    map: impl Fn(&T) -> Result<R, String> + Sync,
) -> Result<Vec<R>, String> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let threads = thread::available_parallelism()
        .map_or(1, |cores| cores.get())
        .min(items.len());
    thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(index) else { break };
                let result = map(item);
                results.lock().unwrap().push((index, result));
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

fn resolve(root: &Path, url: &str) -> PathBuf {
    root.join(url.trim_start_matches('/'))
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn short_hash(content: &str) -> String {
    let digest = Md5::digest(content.as_bytes());
    digest
        .iter()
        .take(5)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The stylesheets and fonts, which all pages share.
struct Sheets {
    /// By root-relative url, in document order
    sources: Vec<(String, String)>,
    font_face_url: String,
    faces: Vec<FontFace>,
    fonts: HashMap<String, Font>,
}

impl Sheets {
    fn load(root: &Path, pages: &[PathBuf]) -> Result<Self, String> {
        let first = Page::load(pages.first().ok_or("no pages given")?)?;
        let sources = first
            .stylesheets
            .into_iter()
            .map(|(_, url)| Ok((url.clone(), read(&resolve(root, &url))?)))
            .collect::<Result<Vec<_>, String>>()?;

        let mut with_font_faces = sources
            .iter()
            .filter(|(_, source)| source.to_lowercase().contains("@font-face"));
        let (url, source) = with_font_faces.next().ok_or("no @font-face rules found")?;
        if let Some((other, _)) = with_font_faces.next() {
            return Err(format!(
                "@font-face rules in more than one stylesheet: {url}, {other}"
            ));
        }

        let faces = css::parse_font_faces(source).map_err(|error| format!("{url}: {error}"))?;
        for (i, face) in faces.iter().enumerate() {
            let is_ambiguous = faces[..i].iter().any(|other| {
                other.url == face.url
                    || (&other.family, &other.weight, &other.style)
                        == (&face.family, &face.weight, &face.style)
            });
            if is_ambiguous {
                return Err(format!("{url}: duplicate @font-face for {}", face.family));
            }
        }
        let fonts = parallel(&faces, |face| {
            let path = resolve(root, &face.url);
            let load = || {
                let sfnt = native::to_sfnt(fs::read(&path).map_err(|error| error.to_string())?)?;
                let character_set = native::character_set(&sfnt)?;
                Ok((
                    face.url.clone(),
                    Font {
                        sfnt,
                        character_set,
                    },
                ))
            };
            load().map_err(|error: String| format!("{}: {error}", path.display()))
        })?;
        Ok(Self {
            font_face_url: url.clone(),
            fonts: fonts.into_iter().collect(),
            faces,
            sources,
        })
    }
}

impl Page {
    fn load(path: &Path) -> Result<Self, String> {
        let source = read(path)?;
        if source.contains("<%") || source.contains("<?") {
            return Err("template syntax is not supported".to_string());
        }
        let document = Html::parse_document(&source);
        let mut stylesheets = Vec::new();
        let mut font_preloads = Vec::new();
        for element in document.root_element().descendent_elements() {
            match element.value().name() {
                "style" => return Err("<style> is not supported".to_string()),
                "link" => {
                    let url = element.attr("href").unwrap_or_default().to_string();
                    match element.attr("rel").unwrap_or_default() {
                        "stylesheet" => {
                            check_stylesheet_link(element, &url)?;
                            stylesheets.push((element.id(), url));
                        }
                        "preload" | "prefetch" => font_preloads.push((element.id(), url)),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(Self {
            path: path.to_path_buf(),
            document,
            stylesheets,
            font_preloads,
        })
    }
}

fn check_stylesheet_link(element: ElementRef, url: &str) -> Result<(), String> {
    if !url.starts_with('/') || url.starts_with("//") || url.contains(['?', '#']) {
        return Err(format!("stylesheet url should be root-relative: {url}"));
    }
    if element.attr("media").is_some() {
        return Err(format!("media attribute is not supported: {url}"));
    }
    Ok(())
}

fn process_page(root: &Path, path: &Path, sheets: &Sheets) -> Result<Output, String> {
    let page = Page::load(path)?;
    if !page
        .stylesheets
        .iter()
        .map(|(_, url)| url)
        .eq(sheets.sources.iter().map(|(url, _)| url))
    {
        return Err("expected every page to use the same stylesheets".to_string());
    }

    let parsed = sheets
        .sources
        .iter()
        .map(|(_, source)| css::parse(source))
        .collect::<Result<Vec<_>, _>>()?;
    let parsed: Vec<_> = parsed.iter().map(Vec::as_slice).collect();
    let usages = trace::trace(&page.document, &Stylesheets::new(&parsed)?, &sheets.faces)?;
    if usages.is_empty() {
        return Err("no text uses any of the fonts".to_string());
    }

    let subset_css = subset_stylesheet(&usages, sheets)?;
    let subset_url = format!("/subfont/fonts-{}.css", short_hash(&subset_css));
    let (fallback_source, fallback_css) = fallback_stylesheet(&usages, sheets)?;
    let fallback_url = format!("/subfont/fallback-{}.css", short_hash(&fallback_source));
    let html = rewrite_page(&page, &usages, sheets, &subset_url, &fallback_url);

    Ok(Output {
        files: vec![
            (page.path, html),
            (resolve(root, &subset_url), subset_css),
            (resolve(root, &fallback_url), fallback_css),
        ],
        families: usages
            .iter()
            .map(|usage| sheets.faces[usage.face].family.clone())
            .collect(),
    })
}

fn subset_stylesheet(usages: &[FontUsage], sheets: &Sheets) -> Result<String, String> {
    let mut stylesheet = String::new();
    for usage in usages {
        let face = &sheets.faces[usage.face];
        let codepoints: Vec<u32> = usage.characters.iter().map(|&c| c as u32).collect();
        let woff2 = native::subset_to_woff2(&sheets.fonts[&face.url].sfnt, &codepoints)
            .ok_or_else(|| format!("could not subset {}", face.url))?;
        let announced = announced_codepoints(usage);
        stylesheet.push_str(&face.subset_rule(&BASE64_STANDARD.encode(woff2), &announced)?);
    }

    let used = |face: &FontFace| {
        usages
            .iter()
            .any(|usage| sheets.faces[usage.face].url == face.url)
    };
    let family_used = |face: &FontFace| {
        usages
            .iter()
            .any(|usage| sheets.faces[usage.face].family == face.family)
    };
    for face in sheets
        .faces
        .iter()
        .filter(|face| family_used(face) && !used(face))
    {
        stylesheet.push_str(&face.unused_variant_rule());
    }
    Ok(stylesheet)
}

/// What goes into the `unicode-range` of a subset.
///
/// Characters outside of the BMP end up as two surrogates, a bug in subfont that
/// is kept to get the same output.
fn announced_codepoints(usage: &FontUsage) -> Vec<u32> {
    let mut codepoints: Vec<u32> = usage
        .characters
        .iter()
        .flat_map(|c| {
            c.encode_utf16(&mut [0; 2])
                .iter()
                .map(|&unit| unit as u32)
                .collect::<Vec<_>>()
        })
        .collect();
    if !usage.characters.contains(&' ') {
        // Keeps Chrome from downloading the full font just for the space
        codepoints.push(' ' as u32);
    }
    codepoints.sort_unstable();
    codepoints
}

/// All original `@font-face` rules, as (source, minified source).
fn fallback_stylesheet(usages: &[FontUsage], sheets: &Sheets) -> Result<(String, String), String> {
    // Families that lack some of the page's characters get a unicode-range, so that
    // browsers don't download the full font looking for them
    let mut added_ranges: HashMap<&str, &[u32]> = HashMap::new();
    for usage in usages {
        let face = &sheets.faces[usage.face];
        let character_set = &sheets.fonts[&face.url].character_set;
        let is_missing_glyphs = usage
            .characters
            .iter()
            .any(|&c| c != '\t' && c != '\n' && character_set.binary_search(&(c as u32)).is_err());
        if is_missing_glyphs {
            added_ranges.entry(&face.family).or_insert(character_set);
        }
    }

    let (mut source, mut minified) = (String::new(), String::new());
    for face in &sheets.faces {
        let added_range = added_ranges
            .get(face.family.as_str())
            .copied()
            .filter(|_| !face.has_unicode_range);
        let (rule_source, rule_minified) = face.fallback_rule(added_range)?;
        source.push_str(&rule_source);
        minified.push_str(&rule_minified);
    }
    Ok((source, minified))
}

fn rewrite_page(
    page: &Page,
    usages: &[FontUsage],
    sheets: &Sheets,
    subset_url: &str,
    fallback_url: &str,
) -> String {
    let is_subset = |url: &str| {
        usages
            .iter()
            .any(|usage| sheets.faces[usage.face].url == url)
    };
    let replaced_stylesheet = page
        .stylesheets
        .iter()
        .find(|(_, url)| *url == sheets.font_face_url);
    let removed = page
        .font_preloads
        .iter()
        .filter(|(_, url)| is_subset(url))
        .chain(replaced_stylesheet)
        .map(|(id, _)| *id)
        .collect();

    let link = |url: &str| format!("<link rel=\"stylesheet\" href=\"{url}\">");
    let edits = html::Edits {
        removed,
        insert_before: page.stylesheets.first().map(|(id, _)| (*id, link(subset_url))),
        append_to_body: format!(
            "<script>(function(){{var el=document.createElement('link');el.href='{fallback_url}';el.rel='stylesheet';document.body.appendChild(el)}}())</script><noscript>{}</noscript>",
            link(fallback_url)
        ),
    };
    let mut out = String::new();
    html::serialize(page.document.tree.root(), &edits, &mut out);
    out
}
