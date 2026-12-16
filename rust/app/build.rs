//! Compila a interface Slint e grava no executável o ícone e os dados de versão do Windows.
//!
//! A versão vem de `APP_VERSION` (`yyyy.MM.dd.NN`), definida pelo workflow Release. Compilações
//! locais ficam em `0.0.0.0`. O SignPath confere a "Versão do produto" antes de assinar.

fn main() {
    slint_build::compile("ui/app.slint").expect("a interface Slint deve compilar");

    println!("cargo:rerun-if-env-changed=APP_VERSION");
    let version = std::env::var("APP_VERSION").unwrap_or_else(|_| "0.0.0.0".into());
    let parts: Vec<u64> = version
        .split('.')
        .map(|part| part.parse().expect("APP_VERSION deve ter só números"))
        .collect();
    assert_eq!(
        parts.len(),
        4,
        "APP_VERSION deve ter quatro partes: {version}"
    );
    assert!(
        parts.iter().all(|part| *part <= 0xFFFF),
        "parte da versão maior que 65535"
    );
    let packed = parts
        .iter()
        .fold(0_u64, |packed, part| (packed << 16) | part);

    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/icons/Atualizador.ico")
        .set("ProductName", "App Updater")
        .set("FileDescription", "App Updater")
        .set("CompanyName", "Lucas Mota")
        .set("LegalCopyright", "Copyright © Lucas Mota")
        .set("OriginalFilename", "Atualizador.Windows.exe")
        .set("ProductVersion", &version)
        .set("FileVersion", &version)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed)
        .set_version_info(winresource::VersionInfo::FILEVERSION, packed);
    resource
        .compile()
        .expect("os recursos do Windows (ícone e versão) devem compilar");
}
