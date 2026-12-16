//! Consulta de nova versão do próprio app na última release do GitHub (`/releases/latest`).
//!
//! As versões seguem o padrão `yyyy.MM.dd.NN` e a tag é `v` + versão. Por segurança, só aceita
//! páginas e downloads hospedados em `https://github.com`.

use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use url::Url;

pub const DEFAULT_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/lucasmota-dev/updater/releases/latest";
/// Instalador publicado pelo workflow Release.
pub const INSTALLER_ASSET_NAME: &str = "Atualizador-Setup.exe";
/// Somas SHA-256 dos binários da mesma release.
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";

/// Versão `yyyy.MM.dd.NN`. A ordem compara ano, mês, dia e sequência.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct AppVersion([u32; 4]);

impl AppVersion {
    pub const LOCAL: Self = Self([0; 4]);

    #[must_use]
    pub const fn new(year: u32, month: u32, day: u32, sequence: u32) -> Self {
        Self([year, month, day, sequence])
    }

    /// Versão deste executável. O workflow Release define `APP_VERSION` na compilação;
    /// compilações locais ficam em `0.0.0.0` e não consultam o GitHub.
    #[must_use]
    pub fn current() -> Self {
        option_env!("APP_VERSION")
            .and_then(Self::parse_tag)
            .unwrap_or(Self::LOCAL)
    }

    /// Converte a tag (`v2026.10.28.01`) em versão. Rejeita tags fora do padrão: precisa ter
    /// quatro números, e ano, mês e dia maiores que zero.
    #[must_use]
    pub fn parse_tag(tag: &str) -> Option<Self> {
        let parts: Vec<&str> = tag.trim_start_matches(['v', 'V']).split('.').collect();
        let [year, month, day, sequence] = parts.as_slice() else {
            return None;
        };
        let number = |text: &str| -> Option<u32> {
            (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
                .then(|| text.parse().ok())
                .flatten()
        };
        let version = Self([
            number(year)?,
            number(month)?,
            number(day)?,
            number(sequence)?,
        ]);
        version.0[..3]
            .iter()
            .all(|&part| part > 0)
            .then_some(version)
    }

    /// Compilações locais (`0.0.0.0`) não são releases.
    #[must_use]
    pub fn is_release(self) -> bool {
        self.0[0] > 0
    }
}

/// Formato do projeto, com dois dígitos: `2026.10.28.01`.
impl fmt::Display for AppVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [year, month, day, sequence] = self.0;
        write!(formatter, "{year}.{month:02}.{day:02}.{sequence:02}")
    }
}

/// Release mais nova. Os links do instalador e das somas só existem quando a release publica
/// os dois arquivos no GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableRelease {
    pub version: AppVersion,
    pub page_url: Url,
    pub installer_url: Option<Url>,
    pub checksums_url: Option<Url>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    /// Compilação local: a consulta não é feita.
    NotApplicable,
    /// A versão em uso é a mais recente publicada.
    UpToDate,
    UpdateAvailable(Box<AvailableRelease>),
    /// Falha de rede, resposta inválida ou release fora do padrão esperado.
    Failed,
}

/// Resposta HTTP mínima.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Fronteira de rede. Os testes usam uma resposta fixa e não acessam a internet.
pub trait HttpGet: Send + Sync {
    /// # Errors
    ///
    /// Devolve a descrição do erro quando a requisição não chega a ter resposta.
    fn get(&self, url: &str) -> Result<HttpResponse, String>;
}

/// Cliente real: SChannel do Windows, proxy do sistema e tempo limite de 10 s.
#[derive(Debug)]
pub struct SystemHttp {
    agent: ureq::Agent,
}

impl Default for SystemHttp {
    fn default() -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(Duration::from_secs(10)))
            .http_status_as_error(false)
            .build()
            .new_agent();
        Self { agent }
    }
}

impl HttpGet for SystemHttp {
    fn get(&self, url: &str) -> Result<HttpResponse, String> {
        let mut response = self
            .agent
            .get(url)
            .header("User-Agent", "App-Updater")
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|error| error.to_string())?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|error| error.to_string())?;
        Ok(HttpResponse { status, body })
    }
}

pub struct UpdateCheckService<H> {
    http: H,
    latest_release_url: String,
}

impl<H: HttpGet> UpdateCheckService<H> {
    pub fn new(http: H, latest_release_url: impl Into<String>) -> Self {
        Self {
            http,
            latest_release_url: latest_release_url.into(),
        }
    }

    /// Consulta a última release e compara com `current`. Nunca falha com erro: problemas de
    /// rede ou de formato viram [`UpdateCheck::Failed`].
    pub fn check(&self, current: AppVersion) -> UpdateCheck {
        if !current.is_release() {
            return UpdateCheck::NotApplicable;
        }
        let Ok(response) = self.http.get(&self.latest_release_url) else {
            return UpdateCheck::Failed;
        };
        if !(200..300).contains(&response.status) {
            return UpdateCheck::Failed;
        }
        let Ok(release) = serde_json::from_str::<GitHubRelease>(&response.body) else {
            return UpdateCheck::Failed;
        };
        if release.draft || release.prerelease {
            return UpdateCheck::Failed;
        }
        let (Some(latest), Some(page_url)) = (
            release.tag_name.as_deref().and_then(AppVersion::parse_tag),
            release.html_url.as_deref().and_then(github_url),
        ) else {
            return UpdateCheck::Failed;
        };
        if latest <= current {
            return UpdateCheck::UpToDate;
        }
        UpdateCheck::UpdateAvailable(Box::new(AvailableRelease {
            version: latest,
            page_url,
            installer_url: find_asset(&release.assets, INSTALLER_ASSET_NAME),
            checksums_url: find_asset(&release.assets, CHECKSUMS_ASSET_NAME),
        }))
    }
}

fn find_asset(assets: &[GitHubAsset], name: &str) -> Option<Url> {
    assets
        .iter()
        .find(|asset| asset.name.as_deref() == Some(name))
        .and_then(|asset| asset.browser_download_url.as_deref())
        .and_then(github_url)
}

/// Aceita só URLs absolutas em `https://github.com`.
fn github_url(text: &str) -> Option<Url> {
    Url::parse(text)
        .ok()
        .filter(|url| url.scheme() == "https" && url.host_str() == Some("github.com"))
}

/// Campos usados da resposta da API do GitHub. Os demais são ignorados.
#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: Option<String>,
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default, deserialize_with = "null_as_empty")]
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: Option<String>,
    browser_download_url: Option<String>,
}

fn null_as_empty<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<GitHubAsset>, D::Error> {
    Ok(Option::<Vec<GitHubAsset>>::deserialize(deserializer)?.unwrap_or_default())
}
