fn main() {
    // The translation macro reads the catalogs during compilation.
    println!("cargo:rerun-if-changed=locales");
}
