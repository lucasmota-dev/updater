//! Paridade com os testes do app .NET (`WingetTests.cs`, `WingetSearchAndInstallTests.cs`,
//! `PackageSearchTests.cs`, `PackageIconTests.cs` e `WingetErrorCodesTests.cs`), com os mesmos
//! dados de entrada e resultados. Os casos marcados "Novo" cobrem correções feitas no Rust.

use updater_core::models::{PackageStatus, UpdatablePackage};
use updater_core::winget::error_codes::{Operation, describe};
use updater_core::winget::{
    parse_search_results, parse_sources, parse_upgrade_list, parse_website,
};
use url::Url;

const ADVICE: &str = "Feche o App Updater e abra-o normalmente.";

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

// ---------------------------------------------------------------- lista de atualizações

#[test]
fn upgrade_list_parses_english_table_with_spaces() {
    let output = "\
Name           Id             Version       Available     Source
----------------------------------------------------------------
Microsoft Edge Microsoft.Edge 155.0.4283.45 156.0.4314.42 winget
1 upgrades available.
";
    let result = parse_upgrade_list(output, "winget");

    assert_eq!(
        result.packages,
        [UpdatablePackage {
            name: "Microsoft Edge".into(),
            id: "Microsoft.Edge".into(),
            installed_version: Some("155.0.4283.45".into()),
            available_version: Some("156.0.4314.42".into()),
            source: "winget".into(),
        }]
    );
    assert!(!result.packages[0].is_version_unknown());
    assert_eq!(result.warnings, Vec::<String>::new());
}

#[test]
fn upgrade_list_accepts_table_without_source_column() {
    // Saída real do WinGet com "--source winget": a coluna Source não aparece.
    let output = "\
Name           Id             Version       Available
---------------------------------------------------------
Microsoft Edge Microsoft.Edge 155.0.4283.45 156.0.4314.58
1 upgrades available.
";
    let result = parse_upgrade_list(output, "winget");

    assert_eq!(result.packages.len(), 1);
    assert_eq!(result.packages[0].id, "Microsoft.Edge");
    assert_eq!(
        result.packages[0].available_version.as_deref(),
        Some("156.0.4314.58")
    );
    assert_eq!(result.packages[0].source, "winget");
    assert_eq!(result.warnings, Vec::<String>::new());
}

#[test]
fn upgrade_list_parses_localized_headers_and_unknown_version() {
    let output = "\
Nome                 ID                 Versão        Disponível     Origem
--------------------------------------------------------------------------------
Editor de Texto      Contoso.Editor     desconhecida  2.0            msstore
";
    let result = parse_upgrade_list(output, "winget");

    assert_eq!(result.packages.len(), 1);
    let package = &result.packages[0];
    assert_eq!(package.id, "Contoso.Editor");
    assert_eq!(package.installed_version, None);
    assert_eq!(package.available_version.as_deref(), Some("2.0"));
    assert_eq!(package.source, "msstore");
    assert!(package.is_version_unknown());
}

#[test]
fn upgrade_list_skips_rows_without_verified_id_or_source() {
    let output = "\
Name       Id             Version Available Source
--------------------------------------------------
Good App   Good.App       1.0     2.0       winget
Broken App                  1.0     2.0
";
    let result = parse_upgrade_list(output, "winget");

    assert_eq!(result.packages.len(), 1);
    assert_eq!(result.packages[0].id, "Good.App");
    assert_eq!(result.warnings.len(), 1);
}

#[test]
fn upgrade_list_reads_second_table_with_its_own_columns() {
    // Saída real: pacotes que exigem seleção explícita vêm numa segunda tabela, com outras larguras.
    let output = "\
Name               Id             Version       Available
-------------------------------------------------------------
GitHub Copilot CLI GitHub.Copilot 1.0.117       1.0.118
Microsoft Edge     Microsoft.Edge 155.0.4283.45 156.0.4314.58
3 upgrades available.

The following packages have an upgrade available, but require explicit targeting for upgrade:
Name           Id                   Version     Available
-----------------------------------------------------------
Android Studio Google.AndroidStudio 2026.2.2.10 2026.2.2.11
";
    let result = parse_upgrade_list(output, "winget");

    let ids: Vec<&str> = result.packages.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        ["GitHub.Copilot", "Microsoft.Edge", "Google.AndroidStudio"]
    );
    let studio = &result.packages[2];
    assert_eq!(studio.name, "Android Studio");
    assert_eq!(studio.installed_version.as_deref(), Some("2026.2.2.10"));
    assert_eq!(studio.available_version.as_deref(), Some("2026.2.2.11"));
    assert_eq!(result.warnings, Vec::<String>::new());
}

#[test]
fn upgrade_list_returns_warning_for_unknown_header() {
    let result = parse_upgrade_list("Nenhuma atualização encontrada.", "winget");

    assert_eq!(result.packages, Vec::new());
    assert_eq!(result.warnings.len(), 1);
}

#[test]
fn upgrade_list_deduplicates_by_id_and_source() {
    let output = "\
Name       Id             Version Available Source
--------------------------------------------------
First App  Contoso.App    1.0     2.0       winget
Same App   Contoso.App    1.0     2.0       winget
Store App  Contoso.App    1.0     2.0       msstore
";
    let result = parse_upgrade_list(output, "winget");

    assert_eq!(result.packages.len(), 2);
    assert_eq!(result.warnings.len(), 1);
    assert_eq!(result.packages[1].source, "msstore");
}

#[test]
fn upgrade_list_parses_real_output_with_crlf() {
    // Novo: saída capturada nesta máquina (WinGet v1.30.320), com fim de linha CRLF.
    let output = "Name               Id             Version       Available\r\n\
-------------------------------------------------------------\r\n\
GitHub Copilot CLI GitHub.Copilot 1.0.127       1.0.128\r\n\
Microsoft Edge     Microsoft.Edge 155.0.4283.45 156.0.4314.58\r\n\
3 upgrades available.\r\n\
\r\n\
The following packages have an upgrade available, but require explicit targeting for upgrade:\r\n\
Name           Id                   Version     Available\r\n\
----------------------------------------------------------\r\n\
Android Studio Google.AndroidStudio 2026.2.2.10 2026.2.3.6\r\n";
    let result = parse_upgrade_list(output, "winget");

    let ids: Vec<&str> = result.packages.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        ["GitHub.Copilot", "Microsoft.Edge", "Google.AndroidStudio"]
    );
    assert_eq!(
        result.packages[2].available_version.as_deref(),
        Some("2026.2.3.6")
    );
    assert_eq!(result.warnings, Vec::<String>::new());
}

#[test]
fn upgrade_list_treats_include_unknown_notice_as_footer() {
    // Novo: no app .NET esta linha não era reconhecida como rodapé e virava um pacote falso.
    let output = "\
Name           Id             Version       Available
---------------------------------------------------------
Microsoft Edge Microsoft.Edge 155.0.4283.45 156.0.4314.58
1 package(s) have version numbers that cannot be determined. Use --include-unknown to see all results.
";
    let result = parse_upgrade_list(output, "winget");

    assert_eq!(result.packages.len(), 1);
    assert_eq!(result.warnings, Vec::<String>::new());
}

#[test]
fn upgrade_list_rejects_unknown_sentence_as_package() {
    // Novo: um rodapé desconhecido recortado nas colunas gera um "ID" com espaços e é descartado.
    let output = "\
Name           Id             Version       Available
---------------------------------------------------------
Microsoft Edge Microsoft.Edge 155.0.4283.45 156.0.4314.58
Some new notice that this parser does not know about yet.
";
    let result = parse_upgrade_list(output, "winget");

    assert_eq!(result.packages.len(), 1);
    assert_eq!(result.warnings.len(), 1);
}

#[test]
fn upgrade_list_parses_spanish_headers() {
    // Novo: cabeçalhos do recurso oficial es-ES do WinGet (o app .NET não reconhecia "Versión").
    let output = "\
Nombre         Id             Versión       Disponible    Origen
----------------------------------------------------------------
Microsoft Edge Microsoft.Edge 155.0.4283.45 156.0.4314.58 winget
";
    let result = parse_upgrade_list(output, "winget");

    assert_eq!(result.packages.len(), 1);
    assert_eq!(result.packages[0].id, "Microsoft.Edge");
    assert_eq!(
        result.packages[0].installed_version.as_deref(),
        Some("155.0.4283.45")
    );
}

// ---------------------------------------------------------------- pesquisa

#[test]
fn search_parses_standard_search_table() {
    let output = "\
Name                       Id                         Version                 Match
------------------------------------------------------------------------------------------
VLC media player           VideoLAN.VLC               3.0.24                  Moniker: vlc
pympress                   Cimbali.pympress           1.8.6                   Tag: vlc
";
    let packages = parse_search_results(output, "winget");

    assert_eq!(packages.len(), 2);
    assert_eq!(packages[0].name, "VLC media player");
    assert_eq!(packages[0].id, "VideoLAN.VLC");
    assert_eq!(packages[0].version.as_deref(), Some("3.0.24"));
    assert_eq!(packages[0].source, "winget");
    assert_eq!(packages[0].publisher, "VideoLAN");
    assert_eq!(packages[0].match_text.as_deref(), Some("Moniker: vlc"));
    assert_eq!(packages[1].name, "pympress");
    assert_eq!(packages[1].id, "Cimbali.pympress");
    assert_eq!(packages[1].publisher, "Cimbali");
}

#[test]
fn search_parses_multi_source_table() {
    let output = "\
Name       Id             Version   Source
------------------------------------------
VLC        XPDM1ZW6815MQM Unknown   msstore
VLC Player VideoLAN.VLC   3.0.24    winget
";
    let packages = parse_search_results(output, "winget");

    assert_eq!(packages.len(), 2);
    assert_eq!(packages[0].id, "XPDM1ZW6815MQM");
    assert_eq!(packages[0].source, "msstore");
    assert_eq!(packages[0].version, None);
    assert_eq!(packages[1].source, "winget");
}

#[test]
fn search_returns_empty_for_unrecognized_output() {
    assert_eq!(
        parse_search_results("Nenhum pacote encontrado.", "winget"),
        Vec::new()
    );
}

#[test]
fn search_parses_real_firefox_output() {
    // Trecho real de "winget search firefox --source winget" (PackageSearchTests.cs).
    let output = "\
Name                                   Id                                Version  Match
------------------------------------------------------------------------------------------------
Mozilla Firefox                        Mozilla.Firefox                   156.0.1
Mozilla Firefox (pt-BR)                Mozilla.Firefox.pt-BR             156.0.1
Mozilla Firefox ESR (pt-BR)            Mozilla.Firefox.ESR.pt-BR         153.6.0
Mozilla Firefox (de)                   Mozilla.Firefox.de                156.0.1
Ablaze Floorp                          Ablaze.Floorp                     12.18.1  Tag: firefox-fork
";
    let packages = parse_search_results(output, "winget");

    let ids: Vec<&str> = packages.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "Mozilla.Firefox",
            "Mozilla.Firefox.pt-BR",
            "Mozilla.Firefox.ESR.pt-BR",
            "Mozilla.Firefox.de",
            "Ablaze.Floorp"
        ]
    );
    assert_eq!(packages[0].match_text, None);
    assert_eq!(packages[4].match_text.as_deref(), Some("Tag: firefox-fork"));
}

#[test]
fn search_uses_default_source_when_cell_is_empty() {
    // Mesmo comportamento do app .NET: na pesquisa, origem vazia vale a origem padrão.
    let output = "\
Name   Id         Version Source
--------------------------------
App    Test.App   1.0
";
    let packages = parse_search_results(output, "winget");

    assert_eq!(packages[0].source, "winget");
}

// ---------------------------------------------------------------- fontes

#[test]
fn sources_parse_configured_sources() {
    let output = "\
Name        Argument                                      Explicit
------------------------------------------------------------------
msstore     https://storeedgefd.dsx.mp.microsoft.com/v9.0 false
winget      https://cdn.winget.microsoft.com/cache        false
winget-font https://cdn.winget.microsoft.com/fonts         true
";
    let sources = parse_sources(output);

    assert_eq!(sources.len(), 3);
    assert_eq!(sources[0].name, "msstore");
    assert!(!sources[0].is_explicit);
    assert_eq!(
        sources[1].argument,
        "https://cdn.winget.microsoft.com/cache"
    );
    assert!(sources[2].is_explicit);
}

#[test]
fn sources_return_empty_without_header() {
    assert_eq!(parse_sources("Falha ao abrir as fontes."), Vec::new());
}

// ---------------------------------------------------------------- winget show

#[test]
fn website_reads_english_homepage() {
    let output = "\
Found PowerToys [Microsoft.PowerToys]
Version: 0.102.3001
Publisher Url: https://github.com/microsoft
Homepage: https://github.com/microsoft/PowerToys
Documentation:
  Wiki: https://github.com/microsoft/PowerToys/wiki
";
    assert_eq!(
        parse_website(output),
        Some(url("https://github.com/microsoft/PowerToys"))
    );
}

#[test]
fn website_reads_portuguese_labels_and_falls_back_to_publisher() {
    assert_eq!(
        parse_website(
            "Encontrado Firefox [Mozilla.Firefox]\r\nPágina inicial: https://www.mozilla.org/firefox/\r\n"
        ),
        Some(url("https://www.mozilla.org/firefox/"))
    );
    assert_eq!(
        parse_website("URL do Fornecedor: https://www.videolan.org/\n"),
        Some(url("https://www.videolan.org/"))
    );
}

#[test]
fn website_upgrades_http_and_ignores_indented_or_invalid_lines() {
    assert_eq!(
        parse_website("Homepage: http://example.com/app"),
        Some(url("https://example.com/app"))
    );
    assert_eq!(parse_website("  Homepage: https://example.com"), None);
    assert_eq!(parse_website("Homepage: ftp://example.com"), None);
    assert_eq!(parse_website("Nenhum pacote encontrado."), None);
}

#[test]
fn website_drops_explicit_http_port_when_upgrading() {
    // Mesmo comportamento do app .NET (UriBuilder com Port = -1).
    assert_eq!(
        parse_website("Homepage: http://example.com:8080/app"),
        Some(url("https://example.com/app"))
    );
}

#[test]
fn website_label_is_case_insensitive() {
    assert_eq!(
        parse_website("HOMEPAGE: https://example.com/"),
        Some(url("https://example.com/"))
    );
}

// ---------------------------------------------------------------- códigos de saída

#[test]
fn describe_maps_official_codes() {
    let cases: [(u32, PackageStatus, &str); 7] = [
        (0x8A15_002B, PackageStatus::Ignored, "Já instalado"),
        (0x8A15_0061, PackageStatus::Ignored, "Já instalado"),
        (
            0x8A15_0019,
            PackageStatus::RequiresElevation,
            "administrador",
        ),
        (
            0x8A15_0056,
            PackageStatus::Failed,
            "não aceita rodar como administrador",
        ),
        (0x8A15_0011, PackageStatus::Failed, "hash"),
        (0x8A15_0101, PackageStatus::Failed, "aberto"),
        (0x8A15_0109, PackageStatus::RestartRequired, "Reinicie"),
    ];
    for (code, status, text) in cases {
        let described = describe(code.cast_signed(), Operation::Install, ADVICE)
            .unwrap_or_else(|| panic!("código {code:#X} deveria estar mapeado"));
        assert_eq!(described.status, status, "{code:#X}");
        assert!(
            described.message.contains(text),
            "{code:#X}: {}",
            described.message
        );
    }
}

#[test]
fn describe_includes_operation_and_elevation_advice() {
    let admin = describe(5, Operation::Upgrade, ADVICE).unwrap();
    assert_eq!(
        admin.message,
        "A atualização exige permissão de administrador."
    );

    let prohibited = describe(0x8A15_007D_u32.cast_signed(), Operation::Install, ADVICE).unwrap();
    assert!(prohibited.message.ends_with(ADVICE));
}

#[test]
fn describe_unknown_code_returns_none() {
    assert_eq!(describe(12345, Operation::Install, ADVICE), None);
}
