use std::fs;
use std::path::PathBuf;

fn sources(dir: &str, extension: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("{dir}: {error}"))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|found| found == extension))
        .collect();
    files.sort();
    files
}

fn main() {
    println!("cargo:rerun-if-changed=native");
    println!("cargo:rerun-if-changed=vendor");

    let includes = [
        "vendor/harfbuzz/src",
        "vendor/woff2/include",
        "vendor/brotli/c/include",
    ];

    // Defines mirror harfbuzzjs' build-subset.sh
    cc::Build::new()
        .cpp(true)
        .std("c++11")
        .opt_level(2)
        .warnings(false)
        .flag_if_supported("-fno-exceptions")
        .flag_if_supported("-fno-rtti")
        .define("HB_TINY", None)
        .define("HB_USE_INTERNAL_QSORT", None)
        .define("HB_EXPERIMENTAL_API", None)
        .define("HB_CONFIG_OVERRIDE_H", "\"hb-config.h\"")
        .include("native")
        .file("vendor/harfbuzz/src/harfbuzz-subset.cc")
        .compile("subfont_harfbuzz");

    cc::Build::new()
        .cpp(true)
        .std("c++11")
        .opt_level(2)
        .warnings(false)
        .includes(includes)
        .files(sources("vendor/woff2/src", "cc"))
        .file("native/shim.cc")
        .compile("subfont_woff2");

    cc::Build::new()
        .opt_level(2)
        .warnings(false)
        .includes(includes)
        .files(sources("vendor/brotli/c/common", "c"))
        .files(sources("vendor/brotli/c/enc", "c"))
        .files(sources("vendor/brotli/c/dec", "c"))
        .compile("subfont_brotli");
}
