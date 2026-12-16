//! Ícone do site do aplicativo, baixado com restrições:
//!
//! - só `https` na porta 443, nunca `localhost`, `.local` ou IP privado;
//! - a conexão só é aberta com IPs públicos, conferidos depois da resolução de DNS (um nome
//!   público não pode apontar para a rede interna);
//! - páginas até 512 KB e imagens até 1 MB, com tempo limite de 8 s;
//! - SVG é recusado; a imagem precisa ter assinatura de bitmap conhecida.

use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use image::DynamicImage;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use url::Url;

use super::decode;

const MAX_PAGE_BYTES: u64 = 512 * 1024;
const MAX_IMAGE_BYTES: u64 = 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

pub struct WebIcons {
    agent: ureq::Agent,
}

impl Default for WebIcons {
    fn default() -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let config = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .max_redirects(5)
            .http_status_as_error(false)
            .user_agent("AppUpdater/1.0 (Windows; icon fetcher)")
            .accept("text/html,image/png,image/x-icon,image/*;q=0.8,*/*;q=0.5")
            .build();
        Self {
            agent: ureq::Agent::with_parts(config, DefaultConnector::new(), PublicOnlyResolver),
        }
    }
}

impl WebIcons {
    /// Ícone do site, ou `None` em qualquer falha.
    #[must_use]
    pub fn download(&self, website: &Url) -> Option<DynamicImage> {
        if !is_allowed_address(website) {
            return None;
        }
        let html = if is_github_repository(website) {
            None
        } else {
            self.get(website, MAX_PAGE_BYTES, true)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        };
        find_icon_candidates(website, html.as_deref())
            .iter()
            .filter(|candidate| is_allowed_address(candidate))
            .filter_map(|candidate| self.get(candidate, MAX_IMAGE_BYTES, false))
            .filter(|bytes| has_bitmap_signature(bytes))
            .find_map(|bytes| decode(&bytes))
    }

    /// Corpo da resposta, limitado a `max_bytes`. Com `allow_truncated`, corta em vez de recusar.
    fn get(&self, url: &Url, max_bytes: u64, allow_truncated: bool) -> Option<Vec<u8>> {
        use ureq::ResponseExt;

        let mut response = self.agent.get(url.as_str()).call().ok()?;
        let final_url = Url::parse(&response.get_uri().to_string()).ok()?;
        if !response.status().is_success() || !is_allowed_address(&final_url) {
            return None;
        }
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(max_bytes + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if u64::try_from(bytes.len()).ok()? > max_bytes {
            if !allow_truncated {
                return None;
            }
            bytes.truncate(usize::try_from(max_bytes).ok()?);
        }
        Some(bytes)
    }
}

/// Candidatos, do melhor para o pior: ícones declarados na página (maiores e `apple-touch-icon`
/// primeiro) e, por último, `/favicon.ico`. Para repositórios do GitHub, o avatar do dono.
#[must_use]
pub fn find_icon_candidates(website: &Url, html: Option<&str>) -> Vec<Url> {
    if is_github_repository(website) {
        let owner = website
            .path_segments()
            .and_then(|mut segments| segments.next())
            .unwrap_or_default();
        return Url::parse(&format!("https://github.com/{owner}.png?size=128"))
            .into_iter()
            .collect();
    }
    let mut candidates: Vec<Url> = html.map_or_default(|html| parse_icon_links(html, website));
    if let Ok(favicon) = website.join("/favicon.ico") {
        candidates.push(favicon);
    }
    let mut unique = Vec::new();
    for candidate in candidates {
        if !unique.contains(&candidate) {
            unique.push(candidate);
        }
    }
    unique
}

/// Ícones declarados em `<link rel="...icon..." href="...">`, ordenados por tamanho, com
/// `apple-touch-icon` primeiro. Ignora `mask-icon`, SVG e endereços que não sejam `https`.
#[must_use]
pub fn parse_icon_links(html: &str, base: &Url) -> Vec<Url> {
    let lowered = html.to_ascii_lowercase();
    let mut links: Vec<(Url, u32)> = Vec::new();
    let mut search_from = 0;
    while let Some(start) = lowered[search_from..].find("<link") {
        let start = search_from + start;
        let Some(length) = lowered[start..].find('>') else {
            break;
        };
        let tag = &html[start..start + length];
        search_from = start + length;

        let attributes = parse_attributes(tag);
        let attribute = |name: &str| {
            attributes
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        let (Some(rel), Some(href)) = (attribute("rel"), attribute("href")) else {
            continue;
        };
        let rel = rel.to_ascii_lowercase();
        if !rel.contains("icon") || rel.contains("mask-icon") {
            continue;
        }
        let is_svg = href
            .split('?')
            .next()
            .is_some_and(|path| path.to_ascii_lowercase().ends_with(".svg"))
            || attribute("type").is_some_and(|kind| kind.to_ascii_lowercase().contains("svg"));
        let Ok(url) = base.join(href.trim()) else {
            continue;
        };
        if is_svg || url.scheme() != "https" {
            continue;
        }
        let size = attribute("sizes").map_or(0, largest_size);
        let bonus = if rel.contains("apple-touch-icon") {
            1000
        } else {
            0
        };
        links.push((url, bonus + size));
    }
    links.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    links.into_iter().map(|(url, _)| url).collect()
}

/// Atributos `nome="valor"`, `nome='valor'` ou `nome=valor` de uma tag.
fn parse_attributes(tag: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let mut rest = tag.trim_start_matches("<link").trim_start_matches("<LINK");
    while let Some(equals) = rest.find('=') {
        let name = rest[..equals]
            .rsplit(|c: char| c.is_whitespace())
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let after = rest[equals + 1..].trim_start();
        let (value, remaining) = if let Some(quote @ ('"' | '\'')) = after.chars().next() {
            let inner = &after[1..];
            let end = inner.find(quote).unwrap_or(inner.len());
            (&inner[..end], inner.get(end + 1..).unwrap_or_default())
        } else {
            let end = after
                .find(|c: char| c.is_whitespace() || c == '>')
                .unwrap_or(after.len());
            (&after[..end], &after[end..])
        };
        if !name.is_empty() {
            attributes.push((name, decode_html(value)));
        }
        rest = remaining;
    }
    attributes
}

fn decode_html(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Maior largura em `sizes="16x16 180x180"`.
fn largest_size(sizes: &str) -> u32 {
    sizes
        .split_whitespace()
        .filter_map(|size| size.split(['x', 'X']).next()?.parse().ok())
        .max()
        .unwrap_or(0)
}

/// Só `https`, porta 443, nome com ponto que não termine em `.local`, ou IP público.
#[must_use]
pub fn is_allowed_address(url: &Url) -> bool {
    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        return false;
    }
    match url.host() {
        Some(url::Host::Domain(host)) => {
            host.contains('.')
                && !host.to_ascii_lowercase().ends_with(".local")
                && host != "localhost"
        }
        Some(url::Host::Ipv4(address)) => is_public_ip(IpAddr::V4(address)),
        Some(url::Host::Ipv6(address)) => is_public_ip(IpAddr::V6(address)),
        None => false,
    }
}

/// Endereço público: não é loopback, não especificado, privado, CGNAT, link-local nem local
/// exclusivo de IPv6.
#[must_use]
pub fn is_public_ip(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(a == 0
                || a == 10
                || a == 127
                || (a == 100 && (64..=127).contains(&b))
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || (first & 0xffc0) == 0xfe80 // link-local
                || (first & 0xffc0) == 0xfec0 // site-local
                || (first & 0xfe00) == 0xfc00) // local exclusivo
        }
    }
}

fn is_github_repository(website: &Url) -> bool {
    website.host_str() == Some("github.com") && !website.path().trim_matches('/').is_empty()
}

fn has_bitmap_signature(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47])
        || bytes.starts_with(&[0x00, 0x00, 0x01, 0x00])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF8")
        || bytes.starts_with(b"BM")
        || (bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP")
}

/// Resolve o nome normalmente e descarta os IPs que não são públicos. Sem nenhum IP público, a
/// conexão não é aberta.
#[derive(Debug)]
struct PublicOnlyResolver;

impl Resolver for PublicOnlyResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let resolved = DefaultResolver::default().resolve(uri, config, timeout)?;
        let mut public = self.empty();
        for address in resolved
            .iter()
            .filter(|address: &&SocketAddr| is_public_ip(address.ip()))
        {
            public.push(*address);
        }
        if public.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(public)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn allows_only_public_https_addresses() {
        assert!(is_allowed_address(&url("https://www.mozilla.org/firefox/")));
        assert!(is_allowed_address(&url("https://8.8.8.8/")));
        for blocked in [
            "http://www.mozilla.org/",
            "https://www.mozilla.org:8443/",
            "https://localhost/",
            "https://intranet/",
            "https://printer.local/",
            "https://127.0.0.1/",
            "https://10.0.0.5/",
            "https://192.168.1.1/",
            "https://172.20.0.1/",
            "https://169.254.169.254/",
            "https://100.64.0.1/",
            "https://[::1]/",
            "https://[fe80::1]/",
            "https://[fd00::1]/",
            "https://[::ffff:10.0.0.1]/",
        ] {
            assert!(!is_allowed_address(&url(blocked)), "{blocked}");
        }
    }

    #[test]
    fn public_ip_rules() {
        assert!(is_public_ip(IpAddr::V4(Ipv4Addr::new(140, 82, 112, 3))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));
        assert!(is_public_ip(IpAddr::V6(Ipv6Addr::new(
            0x2606, 0x4700, 0, 0, 0, 0, 0, 0x1111
        ))));
    }

    #[test]
    fn parses_icon_links_by_priority() {
        let base = url("https://example.com/app/");
        let html = r#"
            <link rel="icon" href="/favicon-16.png" sizes="16x16">
            <LINK REL="icon" HREF="/favicon-32.png" SIZES="32x32">
            <link rel='apple-touch-icon' href='touch.png'>
            <link rel="mask-icon" href="/mask.svg">
            <link rel="icon" type="image/svg+xml" href="/icon">
            <link rel="icon" href="/logo.svg?v=2">
            <link rel="icon" href="http://example.com/insecure.png" sizes="512x512">
            <link rel="stylesheet" href="/style.css">
            <link rel="shortcut icon" href="/a.ico?x=1&amp;y=2">
        "#;

        let links: Vec<String> = parse_icon_links(html, &base)
            .into_iter()
            .map(String::from)
            .collect();

        assert_eq!(
            links,
            [
                "https://example.com/app/touch.png",
                "https://example.com/favicon-32.png",
                "https://example.com/favicon-16.png",
                "https://example.com/a.ico?x=1&y=2",
            ]
        );
    }

    #[test]
    fn candidates_end_with_favicon_and_use_github_avatar() {
        let candidates = find_icon_candidates(&url("https://example.com/"), Some(""));
        assert_eq!(candidates, [url("https://example.com/favicon.ico")]);

        let github = find_icon_candidates(&url("https://github.com/microsoft/PowerToys"), None);
        assert_eq!(github, [url("https://github.com/microsoft.png?size=128")]);
    }

    #[test]
    fn recognizes_bitmap_signatures() {
        assert!(has_bitmap_signature(&[0x89, 0x50, 0x4E, 0x47, 0, 0]));
        assert!(has_bitmap_signature(&[0, 0, 1, 0, 1, 0]));
        assert!(!has_bitmap_signature(b"<svg xmlns"));
        assert!(!has_bitmap_signature(b"<html>"));
    }
}
