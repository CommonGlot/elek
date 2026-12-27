// Builds the vendored Lexbor (static) and the C shim that walks its DOM.
fn main() {
    let dst = cmake::Config::new("vendor/lexbor")
        .define("LEXBOR_BUILD_SHARED", "OFF")
        .define("LEXBOR_BUILD_STATIC", "ON")
        .define("LEXBOR_BUILD_TESTS", "OFF")
        .define("LEXBOR_BUILD_EXAMPLES", "OFF")
        .define("LEXBOR_BUILD_UTILS", "OFF")
        .define("CMAKE_POSITION_INDEPENDENT_CODE", "ON")
        .profile("Release")
        .build();
    // the shim first: static libraries are linked in order
    cc::Build::new()
        .file("src/shim.c")
        .include(dst.join("include"))
        .define("LEXBOR_STATIC", None)
        .opt_level(3)
        .compile("elekshim");
    for d in ["lib", "lib64"] {
        println!("cargo:rustc-link-search=native={}", dst.join(d).display());
    }
    println!("cargo:rustc-link-lib=static=lexbor_static");
    println!("cargo:rerun-if-changed=src/shim.c");
}
