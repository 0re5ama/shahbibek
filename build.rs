fn main() {
    println!("cargo:rerun-if-changed=migrations");
    if std::env::var_os("CARGO_FEATURE_EMBED_DASHBOARD").is_some() {
        println!("cargo:rerun-if-changed=web/dist");
        assert!(
            std::path::Path::new("web/dist/index.html").is_file(),
            "Build the dashboard with npm --prefix web run build before enabling embed-dashboard"
        );
    }
}
