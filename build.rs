fn main() {
    // Widgets follow the theme (light or dark): see Palette in ui/app.slint.
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        // Interface text in English from translations/en (Portuguese is the text as written).
        .with_bundled_translations("translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    println!("cargo:rerun-if-changed=translations");
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI");
    // The program's icon (Explorer, taskbar); skipped when no resource compiler.
    #[cfg(windows)]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("images/icon.ico");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icon not embedded: {e}");
        }
    }
}
