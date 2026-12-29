fn main() {
    // The mockup files are used where they are, so they are also a build input here.
    println!("cargo:rerun-if-changed=../../docs/design/gui/ui");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        // Test 9 looks rows up by element type.
        .with_debug_info(true)
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/spike.slint", config).expect("Slint compile failed");
}
