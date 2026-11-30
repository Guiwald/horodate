fn main() {
    // Thème clair imposé : sinon, téléphone en mode sombre, les champs et boutons de Slint passent en
    // texte blanc sur notre fond clair (constaté sur un téléphone en mode sombre).
    let config = slint_build::CompilerConfiguration::new().with_style("material-light".into());
    slint_build::compile_with_config("ui/essai.slint", config).expect("compilation Slint");
}
