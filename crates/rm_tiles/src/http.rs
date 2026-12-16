//! Cliente HTTP unificado para redes domésticas e corporativas (`reqwest` + `WinHTTP` no Windows).
//!
//! Trata automaticamente proxy do sistema, scripts `.pac`/`WPAD`, autenticação `Active Directory`
//! (`Negotiate`/`Kerberos`/`NTLM`), certificados CA corporativos e diagnóstico de conectividade.

use reqwest::header::{ACCEPT_LANGUAGE, ETAG, IF_NONE_MATCH, REFERER, SERVER, USER_AGENT};
use serde::{Deserialize, Serialize};
use std::error::Error as StdError;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

#[cfg(windows)]
use crate::winhttp::{WinHttpRequestOpts, WinHttpSession, detect_windows_system_proxy};

const BROWSER_COMPAT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const BROWSER_ACCEPT_LANGUAGE: &str = "pt-BR,pt;q=0.9,en-US;q=0.8,en;q=0.7";
const ARCGIS_WAYBACK_REFERER: &str = "https://livingatlas.arcgis.com/";

const DEFAULT_RUSTMAPS_USER_AGENT: &str =
    concat!("RustMaps/", env!("CARGO_PKG_VERSION"), " (Desktop GIS)");

/// Estratégia de proxy utilizada nas requisições HTTP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProxyMode {
    /// Detecta automaticamente proxy do sistema, variáveis de ambiente e `PAC`/`WPAD`.
    #[default]
    System,
    /// Usa endereço de proxy e credenciais informados manualmente.
    Manual,
    /// Conecta diretamente na internet, ignorando proxies configurados.
    Direct,
}

impl ProxyMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Manual, Self::Direct];
}

/// Motor HTTP selecionado para o tráfego de rede.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HttpBackend {
    /// Usa `reqwest` e alterna automaticamente para `WinHTTP` no Windows quando necessário.
    #[default]
    Auto,
    /// Força a pilha nativa do Windows (`WinHTTP` + `Schannel` + `PAC`/`WPAD` + `AD SSO`).
    WinHttp,
    /// Força o cliente `reqwest` (`rustls`).
    Reqwest,
}

impl HttpBackend {
    pub const ALL: [Self; 3] = [Self::Auto, Self::WinHttp, Self::Reqwest];
}

/// Identificação `User-Agent` enviada nas requisições.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UserAgentPreset {
    #[default]
    RustMaps,
    BrowserCompat,
}

impl UserAgentPreset {
    pub const ALL: [Self; 2] = [Self::RustMaps, Self::BrowserCompat];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RustMaps => DEFAULT_RUSTMAPS_USER_AGENT,
            Self::BrowserCompat => BROWSER_COMPAT_USER_AGENT,
        }
    }
}

/// Preferências persistentes de rede, proxy e TLS do aplicativo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    pub backend: HttpBackend,
    pub proxy_mode: ProxyMode,
    pub proxy_url: String,
    pub proxy_username: String,
    pub proxy_password: String,
    pub no_proxy: String,
    pub custom_ca_cert_path: Option<PathBuf>,
    pub accept_invalid_certs: bool,
    pub force_http1: bool,
    pub user_agent: UserAgentPreset,
    pub timeout_secs: u64,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            backend: HttpBackend::Auto,
            proxy_mode: ProxyMode::System,
            proxy_url: String::new(),
            proxy_username: String::new(),
            proxy_password: String::new(),
            no_proxy: String::new(),
            custom_ca_cert_path: None,
            accept_invalid_certs: false,
            force_http1: false,
            user_agent: UserAgentPreset::RustMaps,
            timeout_secs: 20,
        }
    }
}

/// Resposta HTTP unificada retornada pelo `HttpClient`.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub etag: Option<String>,
    pub server_header: Option<String>,
    pub body: Vec<u8>,
    pub backend_used: &'static str,
}

/// Classificação de falhas de rede para fallback e diagnóstico na UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpErrorKind {
    ProxyAuth,
    Tls,
    Timeout,
    Dns,
    Proxy,
    Connect,
    HttpStatus(u16),
    Other,
}

/// Erro HTTP estruturado com mensagem legível em PT-BR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpError {
    pub kind: HttpErrorKind,
    pub message: String,
}

impl HttpError {
    #[must_use]
    pub fn new(kind: HttpErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl StdError for HttpError {}

/// Resultado individual de um endpoint testado no diagnóstico de rede.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectivityCheckItem {
    pub name: String,
    pub url: String,
    pub ok: bool,
    pub detail: String,
    pub latency_ms: u64,
    pub backend: Option<String>,
    pub error_kind: Option<HttpErrorKind>,
}

/// Relatório consolidado do diagnóstico de conectividade corporativa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectivityReport {
    pub system_proxy_summary: String,
    pub items: Vec<ConnectivityCheckItem>,
    pub suggestion: Option<String>,
}

static GLOBAL_NET_CONFIG: OnceLock<RwLock<NetworkConfig>> = OnceLock::new();
static GLOBAL_NET_VERSION: AtomicU64 = AtomicU64::new(1);

fn global_lock() -> &'static RwLock<NetworkConfig> {
    GLOBAL_NET_CONFIG.get_or_init(|| RwLock::new(NetworkConfig::default()))
}

/// Atualiza a configuração global de rede usada por chamadas auxiliares (`OGC`, `WFS`, `DEM`).
pub fn set_global_network_config(cfg: NetworkConfig) {
    if let Ok(mut guard) = global_lock().write() {
        *guard = cfg;
    }
    GLOBAL_NET_VERSION.fetch_add(1, Ordering::AcqRel);
}

/// Retorna uma cópia da configuração global de rede atual.
#[must_use]
pub fn global_network_config() -> NetworkConfig {
    global_lock()
        .read()
        .map_or_else(|_| NetworkConfig::default(), |guard| guard.clone())
}

/// Versão monotônica incrementada sempre que [`set_global_network_config`] é chamado.
#[must_use]
pub fn global_network_config_version() -> u64 {
    GLOBAL_NET_VERSION.load(Ordering::Acquire)
}

/// Retorna um resumo em PT-BR do proxy detectado no ambiente e no sistema operacional.
#[must_use]
pub fn detect_system_proxy_summary() -> String {
    let env_proxy = first_env_proxy();
    #[cfg(windows)]
    let win_summary = detect_windows_system_proxy().summary_pt_br();
    #[cfg(not(windows))]
    let win_summary = "Padrão do sistema (variáveis de ambiente)".to_owned();

    match env_proxy {
        Some(env_val) => format!("{win_summary} • Variável de ambiente: {env_val}"),
        None => win_summary,
    }
}

fn first_env_proxy() -> Option<String> {
    [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .iter()
    .find_map(|key| std::env::var(key).ok())
    .map(|v| v.trim().to_owned())
    .filter(|v| !v.is_empty())
}

/// Extrai o proxy para `scheme` (`"http"` ou `"https"`) do formato `ProxyServer` do Windows,
/// que pode ser `"host:porta"` simples ou `"http=p1:8080;https=p2:8443"`.
#[must_use]
pub fn parse_windows_proxy_server(raw: &str, scheme: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') {
        return Some(normalize_proxy_url(trimmed));
    }

    let mut fallback_http = None;
    let mut fallback_socks = None;
    for entry in trimmed.split(';') {
        let entry = entry.trim();
        let Some((proto, addr)) = entry.split_once('=') else {
            continue;
        };
        let proto_lower = proto.trim().to_ascii_lowercase();
        let addr_trimmed = addr.trim();
        if addr_trimmed.is_empty() {
            continue;
        }
        if proto_lower == scheme {
            return Some(normalize_proxy_url(addr_trimmed));
        }
        if proto_lower == "http" && fallback_http.is_none() {
            fallback_http = Some(normalize_proxy_url(addr_trimmed));
        } else if proto_lower == "socks" && fallback_socks.is_none() {
            let socks_url = if addr_trimmed.contains("://") {
                addr_trimmed.to_owned()
            } else {
                format!("socks5://{addr_trimmed}")
            };
            fallback_socks = Some(socks_url);
        }
    }
    fallback_http.or(fallback_socks)
}

/// Garante um esquema válido na URL de proxy (`http://` por padrão quando ausente).
#[must_use]
pub fn normalize_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("socks4://")
        || lower.starts_with("socks4a://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks5h://")
    {
        trimmed.to_owned()
    } else {
        format!("http://{trimmed}")
    }
}

/// Verifica se a URL aponta para loopback local (`127.0.0.1`, `localhost`, `[::1]`).
#[must_use]
pub fn is_loopback_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    let authority = rest.split('/').next().unwrap_or(rest);
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if host_port.starts_with("[::1]") {
        return true;
    }
    let host = host_port.split(':').next().unwrap_or(host_port);
    host == "127.0.0.1" || host == "localhost"
}

fn is_socks_proxy(url: &str) -> bool {
    url.trim().to_ascii_lowercase().starts_with("socks")
}

fn load_custom_certificates(path: &Path) -> Result<Vec<reqwest::Certificate>, String> {
    let bytes = fs::read(path).map_err(|err| {
        format!(
            "Não foi possível ler o certificado CA em {}: {err}",
            path.display()
        )
    })?;
    if bytes.is_empty() {
        return Err(format!(
            "O arquivo de certificado CA está vazio: {}",
            path.display()
        ));
    }

    if let Ok(bundle) = reqwest::Certificate::from_pem_bundle(&bytes)
        && !bundle.is_empty()
    {
        return Ok(bundle);
    }
    if let Ok(single_pem) = reqwest::Certificate::from_pem(&bytes) {
        return Ok(vec![single_pem]);
    }
    if let Ok(der) = reqwest::Certificate::from_der(&bytes) {
        return Ok(vec![der]);
    }

    Err(format!(
        "Formato de certificado inválido em {} (use .pem, .crt, .cer ou .der).",
        path.display()
    ))
}

fn build_reqwest_client(cfg: &NetworkConfig) -> Result<reqwest::Client, String> {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let timeout = Duration::from_secs(cfg.timeout_secs.clamp(5, 120));
    let connect_timeout = Duration::from_secs(cfg.timeout_secs.clamp(5, 25));

    let mut builder = reqwest::Client::builder()
        .user_agent(cfg.user_agent.as_str())
        .timeout(timeout)
        .connect_timeout(connect_timeout);

    if cfg.force_http1 {
        builder = builder.http1_only();
    }
    if cfg.accept_invalid_certs {
        builder = builder.danger_accept_invalid_certs(true);
    }
    if let Some(ca_path) = &cfg.custom_ca_cert_path {
        let trimmed = ca_path.to_string_lossy();
        if !trimmed.trim().is_empty() {
            let certs = load_custom_certificates(ca_path)?;
            builder = builder.tls_certs_merge(certs);
        }
    }

    match cfg.proxy_mode {
        ProxyMode::Direct => {
            builder = builder.no_proxy();
        }
        ProxyMode::Manual => {
            let proxy_url = normalize_proxy_url(&cfg.proxy_url);
            if proxy_url.is_empty() {
                return Err(
                    "Informe o endereço do proxy manual (ex.: http://proxy:8080).".to_owned(),
                );
            }
            let mut proxy = reqwest::Proxy::all(&proxy_url)
                .map_err(|err| format!("Endereço de proxy inválido ({proxy_url}): {err}"))?;
            if !cfg.proxy_username.trim().is_empty() {
                proxy = proxy.basic_auth(cfg.proxy_username.trim(), &cfg.proxy_password);
            }
            if !cfg.no_proxy.trim().is_empty() {
                proxy = proxy.no_proxy(reqwest::NoProxy::from_string(cfg.no_proxy.trim()));
            }
            builder = builder.proxy(proxy);
        }
        ProxyMode::System =>
        {
            #[cfg(windows)]
            if first_env_proxy().is_none() {
                let snap = detect_windows_system_proxy();
                if let Some(raw_srv) = &snap.proxy_server
                    && raw_srv.contains('=')
                {
                    let no_proxy = snap
                        .proxy_bypass
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.replace(';', ","));
                    let np_obj = no_proxy.as_deref().and_then(reqwest::NoProxy::from_string);
                    if let Some(http_p) = parse_windows_proxy_server(raw_srv, "http")
                        && let Ok(p) = reqwest::Proxy::http(&http_p)
                    {
                        builder = builder.proxy(p.no_proxy(np_obj.clone()));
                    }
                    if let Some(https_p) = parse_windows_proxy_server(raw_srv, "https")
                        && let Ok(p) = reqwest::Proxy::https(&https_p)
                    {
                        builder = builder.proxy(p.no_proxy(np_obj));
                    }
                }
            }
        }
    }

    builder
        .build()
        .map_err(|err| format!("Falha ao construir cliente HTTP: {err}"))
}

/// Cliente HTTP dual (`reqwest` + `WinHTTP` no Windows) pronto para uso concorrente.
#[derive(Clone)]
pub struct HttpClient {
    config: NetworkConfig,
    reqwest: reqwest::Client,
    prefer_browser_ua: Arc<AtomicBool>,
    #[cfg(windows)]
    winhttp: Option<Arc<WinHttpSession>>,
    #[cfg(windows)]
    winhttp_browser: Arc<OnceLock<Option<Arc<WinHttpSession>>>>,
    #[cfg(windows)]
    prefer_winhttp: Arc<AtomicBool>,
}

impl HttpClient {
    /// Constrói um novo `HttpClient` a partir de `config`.
    pub fn new(config: &NetworkConfig) -> Result<Self, String> {
        let reqwest = build_reqwest_client(config)?;
        let prefer_browser_ua = Arc::new(AtomicBool::new(
            config.user_agent == UserAgentPreset::BrowserCompat,
        ));

        #[cfg(windows)]
        let (winhttp, prefer_winhttp) = init_winhttp_for_config(config)?;

        Ok(Self {
            config: config.clone(),
            reqwest,
            prefer_browser_ua,
            #[cfg(windows)]
            winhttp,
            #[cfg(windows)]
            winhttp_browser: Arc::new(OnceLock::new()),
            #[cfg(windows)]
            prefer_winhttp: Arc::new(AtomicBool::new(prefer_winhttp)),
        })
    }

    /// Indica qual motor HTTP está ativo prioritariamente nesta sessão.
    #[must_use]
    pub fn active_backend_label(&self) -> &'static str {
        #[cfg(windows)]
        {
            if self.winhttp.is_some()
                && (self.config.backend == HttpBackend::WinHttp
                    || self.prefer_winhttp.load(Ordering::Relaxed))
            {
                return "WinHTTP";
            }
        }
        "reqwest"
    }

    fn effective_user_agent_override(&self) -> Option<&'static str> {
        if self.config.user_agent == UserAgentPreset::RustMaps
            && self.prefer_browser_ua.load(Ordering::Relaxed)
        {
            Some(UserAgentPreset::BrowserCompat.as_str())
        } else {
            None
        }
    }

    #[cfg(all(windows, test))]
    fn has_browser_winhttp_session(&self) -> bool {
        self.winhttp_browser
            .get()
            .is_some_and(std::option::Option::is_some)
    }

    /// Executa um `GET` assíncrono com suporte opcional a `If-None-Match` e fallback automático.
    pub async fn get(
        &self,
        url: &str,
        if_none_match: Option<&str>,
    ) -> Result<HttpResponse, HttpError> {
        let initial_ua = self.effective_user_agent_override();
        let resp = self
            .get_with_user_agent(url, if_none_match, initial_ua)
            .await?;

        if resp.status == 403
            && self.config.user_agent == UserAgentPreset::RustMaps
            && initial_ua.is_none()
        {
            let browser_ua = UserAgentPreset::BrowserCompat.as_str();
            if let Ok(retry_resp) = self
                .get_with_user_agent(url, if_none_match, Some(browser_ua))
                .await
            {
                if (200..300).contains(&retry_resp.status) || retry_resp.status == 304 {
                    self.prefer_browser_ua.store(true, Ordering::Relaxed);
                    tracing::info!(
                        "Fallback automático para User-Agent compatível com navegador após HTTP 403 em {url}"
                    );
                }
                return Ok(retry_resp);
            }
        }

        Ok(resp)
    }

    async fn get_with_user_agent(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        user_agent_override: Option<&str>,
    ) -> Result<HttpResponse, HttpError> {
        let browser_profile = self.config.user_agent == UserAgentPreset::BrowserCompat
            || user_agent_override.is_some();

        if is_loopback_url(url) {
            #[cfg(windows)]
            if self.config.backend == HttpBackend::WinHttp
                && let Some(session) = self.winhttp_session_for(browser_profile)
            {
                return self
                    .run_winhttp(
                        session,
                        url,
                        if_none_match,
                        user_agent_override,
                        browser_profile,
                    )
                    .await;
            }
            return self
                .run_reqwest(url, if_none_match, user_agent_override, browser_profile)
                .await;
        }

        match self.config.backend {
            HttpBackend::Reqwest => {
                self.run_reqwest(url, if_none_match, user_agent_override, browser_profile)
                    .await
            }
            HttpBackend::WinHttp => {
                #[cfg(windows)]
                if let Some(session) = self.winhttp_session_for(browser_profile) {
                    return self
                        .run_winhttp(
                            session,
                            url,
                            if_none_match,
                            user_agent_override,
                            browser_profile,
                        )
                        .await;
                }
                self.run_reqwest(url, if_none_match, user_agent_override, browser_profile)
                    .await
            }
            HttpBackend::Auto => {
                #[cfg(windows)]
                {
                    self.get_auto_windows(url, if_none_match, user_agent_override, browser_profile)
                        .await
                }
                #[cfg(not(windows))]
                {
                    self.run_reqwest(url, if_none_match, user_agent_override, browser_profile)
                        .await
                }
            }
        }
    }

    #[cfg(windows)]
    fn winhttp_session_for(&self, browser_profile: bool) -> Option<Arc<WinHttpSession>> {
        if browser_profile && self.config.user_agent == UserAgentPreset::RustMaps {
            let cached = self.winhttp_browser.get_or_init(|| {
                WinHttpSession::new(&self.config, BROWSER_COMPAT_USER_AGENT)
                    .ok()
                    .map(Arc::new)
            });
            if let Some(session) = cached {
                return Some(Arc::clone(session));
            }
        }
        self.winhttp.as_ref().map(Arc::clone)
    }

    #[cfg(windows)]
    async fn get_auto_windows(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        user_agent_override: Option<&str>,
        browser_profile: bool,
    ) -> Result<HttpResponse, HttpError> {
        if self.prefer_winhttp.load(Ordering::Relaxed)
            && let Some(session) = self.winhttp_session_for(browser_profile)
        {
            return self
                .run_winhttp(
                    session,
                    url,
                    if_none_match,
                    user_agent_override,
                    browser_profile,
                )
                .await;
        }

        match self
            .run_reqwest(url, if_none_match, user_agent_override, browser_profile)
            .await
        {
            Ok(resp) => Ok(resp),
            Err(req_err) => {
                if !should_fallback_to_winhttp(req_err.kind) {
                    return Err(req_err);
                }
                let Some(session) = self.winhttp_session_for(browser_profile) else {
                    return Err(req_err);
                };
                match self
                    .run_winhttp(
                        session,
                        url,
                        if_none_match,
                        user_agent_override,
                        browser_profile,
                    )
                    .await
                {
                    Ok(win_resp) => {
                        self.prefer_winhttp.store(true, Ordering::Relaxed);
                        tracing::info!(
                            "Fallback automático para WinHTTP bem-sucedido após falha no reqwest ({:?})",
                            req_err.kind
                        );
                        Ok(win_resp)
                    }
                    Err(win_err) => {
                        if req_err.kind == HttpErrorKind::ProxyAuth
                            || win_err.kind == HttpErrorKind::ProxyAuth
                        {
                            Err(win_err)
                        } else {
                            Err(HttpError::new(
                                win_err.kind,
                                format!("{} | {}", req_err.message, win_err.message),
                            ))
                        }
                    }
                }
            }
        }
    }

    /// Executa um `GET` síncrono (ideal para threads dedicadas como `OGC`, `WFS` e diagnóstico).
    pub fn get_blocking(
        &self,
        url: &str,
        if_none_match: Option<&str>,
    ) -> Result<HttpResponse, HttpError> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| {
                HttpError::new(
                    HttpErrorKind::Other,
                    format!("Falha ao criar runtime HTTP: {err}"),
                )
            })?;
        rt.block_on(self.get(url, if_none_match))
    }

    async fn run_reqwest(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        user_agent_override: Option<&str>,
        browser_profile: bool,
    ) -> Result<HttpResponse, HttpError> {
        let mut req = self.reqwest.get(url);
        if let Some(ua) = user_agent_override {
            req = req.header(USER_AGENT, ua);
        }
        let (accept_lang, referer) = extra_browser_headers_for_url(url, browser_profile);
        if let Some(lang) = accept_lang {
            req = req.header(ACCEPT_LANGUAGE, lang);
        }
        if let Some(ref_url) = referer {
            req = req.header(REFERER, ref_url);
        }
        if let Some(tag) = if_none_match {
            req = req.header(IF_NONE_MATCH, tag);
        }

        let resp = req
            .send()
            .await
            .map_err(|err| classify_reqwest_error(&err))?;

        let status = resp.status().as_u16();
        if status == 407 {
            return Err(HttpError::new(
                HttpErrorKind::ProxyAuth,
                "Proxy corporativo exigiu autenticação (HTTP 407).",
            ));
        }

        let etag = resp
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let server_header = resp
            .headers()
            .get(SERVER)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        if status == 304 {
            return Ok(HttpResponse {
                status,
                etag,
                server_header,
                body: Vec::new(),
                backend_used: "reqwest",
            });
        }

        let bytes = resp
            .bytes()
            .await
            .map_err(|err| classify_reqwest_error(&err))?;

        Ok(HttpResponse {
            status,
            etag,
            server_header,
            body: bytes.to_vec(),
            backend_used: "reqwest",
        })
    }

    #[cfg(windows)]
    async fn run_winhttp(
        &self,
        session: Arc<WinHttpSession>,
        url: &str,
        if_none_match: Option<&str>,
        user_agent_override: Option<&str>,
        browser_profile: bool,
    ) -> Result<HttpResponse, HttpError> {
        let url_owned = url.to_owned();
        let etag_owned = if_none_match.map(str::to_owned);
        let ua_owned = user_agent_override.map(str::to_owned);
        let (accept_lang, referer) = extra_browser_headers_for_url(url, browser_profile);
        let user_owned = self.config.proxy_username.clone();
        let pass_owned = self.config.proxy_password.clone();
        let accept_invalid = self.config.accept_invalid_certs;

        tokio::task::spawn_blocking(move || {
            let opts = WinHttpRequestOpts {
                proxy_username: &user_owned,
                proxy_password: &pass_owned,
                accept_invalid_certs: accept_invalid,
                user_agent_override: ua_owned.as_deref(),
                accept_language: accept_lang,
                referer,
            };
            session.get(&url_owned, etag_owned.as_deref(), &opts)
        })
        .await
        .map_err(|err| {
            HttpError::new(
                HttpErrorKind::Other,
                format!("Falha na tarefa bloqueante WinHTTP: {err}"),
            )
        })?
    }
}

#[cfg(windows)]
fn init_winhttp_for_config(
    config: &NetworkConfig,
) -> Result<(Option<Arc<WinHttpSession>>, bool), String> {
    let has_custom_ca = config
        .custom_ca_cert_path
        .as_ref()
        .is_some_and(|p| !p.to_string_lossy().trim().is_empty());
    let has_socks = (config.proxy_mode == ProxyMode::Manual && is_socks_proxy(&config.proxy_url))
        || (config.proxy_mode == ProxyMode::System
            && first_env_proxy().is_some_and(|p| is_socks_proxy(&p)));

    if config.backend == HttpBackend::Reqwest || has_custom_ca || has_socks {
        return Ok((None, false));
    }

    let session = match WinHttpSession::new(config, config.user_agent.as_str()) {
        Ok(s) => Some(Arc::new(s)),
        Err(err) => {
            if config.backend == HttpBackend::WinHttp {
                return Err(err);
            }
            tracing::warn!("WinHTTP indisponível no modo automático: {err}");
            None
        }
    };

    let prefer = session.is_some()
        && (config.backend == HttpBackend::WinHttp
            || (config.proxy_mode == ProxyMode::System
                && first_env_proxy().is_none()
                && detect_windows_system_proxy().has_complex_proxy()));

    Ok((session, prefer))
}

#[cfg(windows)]
const fn should_fallback_to_winhttp(kind: HttpErrorKind) -> bool {
    matches!(
        kind,
        HttpErrorKind::ProxyAuth
            | HttpErrorKind::Tls
            | HttpErrorKind::Proxy
            | HttpErrorKind::Connect
            | HttpErrorKind::Timeout
    )
}

fn url_host_is_arcgis(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    let authority = rest.split('/').next().unwrap_or(rest);
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port.split(':').next().unwrap_or(host_port);
    host == "arcgis.com" || host.ends_with(".arcgis.com")
}

pub(crate) fn extra_browser_headers_for_url(
    url: &str,
    browser_profile: bool,
) -> (Option<&'static str>, Option<&'static str>) {
    if !browser_profile {
        return (None, None);
    }
    let referer = url_host_is_arcgis(url).then_some(ARCGIS_WAYBACK_REFERER);
    (Some(BROWSER_ACCEPT_LANGUAGE), referer)
}

pub(crate) fn summarize_forbidden_detail(
    server_header: Option<&str>,
    body: &[u8],
) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(srv) = server_header.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("Server: {}", truncate_with_ellipsis(srv, 40)));
    }

    let raw_text = String::from_utf8_lossy(body);
    let snippet = extract_html_title(&raw_text)
        .or_else(|| {
            let cleaned = strip_html_tags(&raw_text);
            (!cleaned.is_empty()).then_some(cleaned)
        })
        .map(|s| truncate_with_ellipsis(&s, 120));

    if let Some(text) = snippet
        && !text.is_empty()
    {
        parts.push(text);
    }

    (!parts.is_empty()).then(|| parts.join(" — "))
}

fn extract_html_title(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let after_open = text.get(start..)?.find('>')? + start + 1;
    let rel_end = lower.get(after_open..)?.find("</title>")?;
    let inner = strip_html_tags(text.get(after_open..after_open + rel_end)?);
    (!inner.is_empty()).then_some(inner)
}

fn strip_html_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(256));
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(idx) = rest.find('<') {
            out.push_str(&rest[..idx]);
            out.push(' ');
            let tag_and_after = &rest[idx..];
            let tag_lower = tag_and_after
                .get(..16)
                .unwrap_or(tag_and_after)
                .to_ascii_lowercase();
            if tag_lower.starts_with("<script") {
                if let Some(end) = tag_and_after.to_ascii_lowercase().find("</script>") {
                    rest = &tag_and_after[end + "</script>".len()..];
                    continue;
                }
            } else if tag_lower.starts_with("<style")
                && let Some(end) = tag_and_after.to_ascii_lowercase().find("</style>")
            {
                rest = &tag_and_after[end + "</style>".len()..];
                continue;
            }
            if let Some(close) = tag_and_after.find('>') {
                rest = &tag_and_after[close + 1..];
            } else {
                break;
            }
        } else {
            out.push_str(rest);
            break;
        }
    }
    collapse_whitespace(&out)
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(256));
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() > 160 {
            break;
        }
    }
    out
}

fn truncate_with_ellipsis(text: &str, max_chars: usize) -> String {
    if let Some((idx, _)) = text.char_indices().nth(max_chars) {
        let prefix = text[..idx].trim_end();
        return format!("{prefix}…");
    }
    text.to_owned()
}

fn classify_reqwest_error(err: &reqwest::Error) -> HttpError {
    if err.is_timeout() {
        return HttpError::new(
            HttpErrorKind::Timeout,
            "Tempo limite esgotado ao aguardar resposta do servidor/proxy.",
        );
    }

    let mut chain = String::new();
    let mut current: Option<&dyn StdError> = Some(err);
    while let Some(node) = current {
        if !chain.is_empty() {
            chain.push_str(" | ");
        }
        chain.push_str(&node.to_string());
        current = node.source();
    }
    let lower = chain.to_ascii_lowercase();

    if lower.contains("certificate")
        || lower.contains("tls")
        || lower.contains("ssl")
        || lower.contains("unknownissuer")
        || lower.contains("unknown issuer")
        || lower.contains("webpki")
        || lower.contains("handshake")
    {
        return HttpError::new(
            HttpErrorKind::Tls,
            format!(
                "Erro de certificado TLS/SSL (possível inspeção HTTPS corporativa). Informe o certificado CA da empresa ou teste com WinHTTP. Detalhe: {chain}"
            ),
        );
    }

    if lower.contains("proxy") || lower.contains("tunnel") {
        return HttpError::new(
            HttpErrorKind::Proxy,
            format!("Falha ao conectar via proxy: {chain}"),
        );
    }

    if lower.contains("dns")
        || lower.contains("resolve")
        || lower.contains("no such host")
        || lower.contains("name or service not known")
    {
        return HttpError::new(
            HttpErrorKind::Dns,
            format!("Falha ao resolver endereço (DNS): {chain}"),
        );
    }

    if err.is_connect() {
        return HttpError::new(
            HttpErrorKind::Connect,
            format!("Não foi possível conectar ao servidor/proxy: {chain}"),
        );
    }

    HttpError::new(HttpErrorKind::Other, format!("Erro de rede: {chain}"))
}

/// Executa uma bateria rápida de testes contra Esri, Esri Wayback, Sentinel-2 e OpenStreetMap.
#[must_use]
pub fn run_connectivity_diagnostics(config: &NetworkConfig) -> ConnectivityReport {
    let system_proxy_summary = detect_system_proxy_summary();
    let mut test_cfg = config.clone();
    test_cfg.timeout_secs = test_cfg.timeout_secs.clamp(5, 12);

    let endpoints = [
        (
            "Esri Satélite (World Imagery)",
            "https://services.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/0/0/0",
        ),
        (
            "Esri Wayback (Imagens Históricas)",
            "https://wayback.maptiles.arcgis.com/arcgis/rest/services/World_Imagery/WMTS/1.0.0/default028mm/MapServer/tile/10/0/0/0",
        ),
        (
            "EOX Sentinel-2 Cloudless",
            "https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless-2021_3857/default/GoogleMapsCompatible/0/0/0.jpg",
        ),
        (
            "OpenStreetMap Padrão",
            "https://tile.openstreetmap.org/0/0/0.png",
        ),
    ];

    let client = match HttpClient::new(&test_cfg) {
        Ok(c) => c,
        Err(err) => {
            let items = endpoints
                .into_iter()
                .map(|(name, url)| ConnectivityCheckItem {
                    name: name.to_owned(),
                    url: url.to_owned(),
                    ok: false,
                    detail: err.clone(),
                    latency_ms: 0,
                    backend: None,
                    error_kind: Some(HttpErrorKind::Other),
                })
                .collect();
            return ConnectivityReport {
                system_proxy_summary,
                items,
                suggestion: Some(
                    "Corrija as configurações de proxy ou certificado CA informadas antes de testar novamente."
                        .to_owned(),
                ),
            };
        }
    };

    let items: Vec<ConnectivityCheckItem> = endpoints
        .into_iter()
        .map(|(name, url)| probe_connectivity_endpoint(&client, name, url))
        .collect();

    let suggestion = build_diagnostic_suggestion(&items, config);
    ConnectivityReport {
        system_proxy_summary,
        items,
        suggestion,
    }
}

fn probe_connectivity_endpoint(
    client: &HttpClient,
    name: &str,
    url: &str,
) -> ConnectivityCheckItem {
    let start = Instant::now();
    let res = client.get_blocking(url, None);
    let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);

    match res {
        Ok(resp) if (200..300).contains(&resp.status) => ConnectivityCheckItem {
            name: name.to_owned(),
            url: url.to_owned(),
            ok: true,
            detail: format!("HTTP {} ({} bytes)", resp.status, resp.body.len()),
            latency_ms,
            backend: Some(resp.backend_used.to_owned()),
            error_kind: None,
        },
        Ok(resp) => {
            let kind = HttpErrorKind::HttpStatus(resp.status);
            let detail = if resp.status == 403
                && let Some(extra) =
                    summarize_forbidden_detail(resp.server_header.as_deref(), &resp.body)
            {
                format!("Servidor/proxy retornou HTTP {} ({extra})", resp.status)
            } else {
                format!("Servidor/proxy retornou HTTP {}", resp.status)
            };
            ConnectivityCheckItem {
                name: name.to_owned(),
                url: url.to_owned(),
                ok: false,
                detail,
                latency_ms,
                backend: Some(resp.backend_used.to_owned()),
                error_kind: Some(kind),
            }
        }
        Err(err) => ConnectivityCheckItem {
            name: name.to_owned(),
            url: url.to_owned(),
            ok: false,
            detail: err.message,
            latency_ms,
            backend: None,
            error_kind: Some(err.kind),
        },
    }
}

fn build_diagnostic_suggestion(
    items: &[ConnectivityCheckItem],
    config: &NetworkConfig,
) -> Option<String> {
    if items.iter().all(|i| i.ok) {
        return Some("Todos os provedores responderam normalmente.".to_owned());
    }
    if items
        .iter()
        .any(|i| i.error_kind == Some(HttpErrorKind::ProxyAuth))
    {
        return Some(
            "O proxy corporativo exigiu autenticação (HTTP 407). Selecione o modo Proxy Manual e informe seu usuário e senha de rede, ou use o motor WinHTTP com SSO."
                .to_owned(),
        );
    }
    if items
        .iter()
        .any(|i| i.error_kind == Some(HttpErrorKind::Tls))
    {
        return Some(
            "Falha de certificado TLS (inspeção HTTPS corporativa). Selecione o arquivo .pem/.crt da CA da empresa, mude o motor para WinHTTP ou habilite 'Ignorar erros TLS' nas opções avançadas."
                .to_owned(),
        );
    }
    let any_ok = items.iter().any(|i| i.ok);
    let failed_only_wayback_403 = any_ok
        && items.iter().filter(|i| !i.ok).all(|i| {
            i.error_kind == Some(HttpErrorKind::HttpStatus(403))
                && i.url.contains("wayback.maptiles.arcgis.com")
        });
    if failed_only_wayback_403 {
        return Some(
            "Os mapas base respondem normalmente, mas o serviço Esri Wayback foi bloqueado pelo proxy/firewall (HTTP 403). Solicite à TI a liberação do domínio wayback.maptiles.arcgis.com, teste com User-Agent compatível com navegador ou utilize o provedor alternativo EOX Sentinel-2 nas Imagens Históricas."
                .to_owned(),
        );
    }
    if items
        .iter()
        .any(|i| i.error_kind == Some(HttpErrorKind::HttpStatus(403)))
    {
        return Some(
            "O proxy/firewall bloqueou a requisição (HTTP 403). Tente ativar 'Compatível com navegador' no User-Agent das opções avançadas."
                .to_owned(),
        );
    }
    if items.iter().any(|i| {
        matches!(
            i.error_kind,
            Some(HttpErrorKind::Proxy | HttpErrorKind::Timeout | HttpErrorKind::Connect)
        )
    }) {
        return if config.proxy_mode == ProxyMode::Direct {
            Some(
                "A conexão direta falhou ou expirou. Tente mudar o Proxy para 'Automático do sistema' ou 'Manual'."
                    .to_owned(),
            )
        } else {
            Some(
                "Não foi possível alcançar os servidores através da rede atual. Confira o endereço do proxy/PAC ou tente forçar HTTP/1.1 nas opções avançadas."
                    .to_owned(),
            )
        };
    }
    if items
        .iter()
        .any(|i| i.error_kind == Some(HttpErrorKind::Dns))
    {
        return Some(
            "Falha de DNS. Em redes corporativas fechadas sem DNS externo, configure o endereço do proxy manualmente."
                .to_owned(),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn parse_windows_proxy_server_formats() {
        assert_eq!(
            parse_windows_proxy_server("proxy.corp:8080", "https").as_deref(),
            Some("http://proxy.corp:8080")
        );
        assert_eq!(
            parse_windows_proxy_server("http=p1:8080;https=p2:8443", "https").as_deref(),
            Some("http://p2:8443")
        );
        assert_eq!(
            parse_windows_proxy_server("http=p1:8080;https=p2:8443", "http").as_deref(),
            Some("http://p1:8080")
        );
        assert_eq!(
            parse_windows_proxy_server("socks=127.0.0.1:1080", "https").as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
        assert_eq!(parse_windows_proxy_server("   ", "https"), None);
    }

    #[test]
    fn normalize_and_loopback_helpers() {
        assert_eq!(normalize_proxy_url("proxy:3128"), "http://proxy:3128");
        assert_eq!(
            normalize_proxy_url("socks5://127.0.0.1:1080"),
            "socks5://127.0.0.1:1080"
        );
        assert!(is_loopback_url("http://127.0.0.1:1234/tile.png"));
        assert!(is_loopback_url("https://localhost:8443/wms"));
        assert!(is_loopback_url("http://[::1]:8080/"));
        assert!(!is_loopback_url("https://services.arcgisonline.com/"));
    }

    #[test]
    fn network_config_serde_backwards_compatible() {
        let cfg: NetworkConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg, NetworkConfig::default());
        assert_eq!(cfg.backend, HttpBackend::Auto);
        assert_eq!(cfg.proxy_mode, ProxyMode::System);
        assert_eq!(cfg.timeout_secs, 20);
    }

    #[test]
    fn build_client_variants_and_invalid_ca_error() {
        for mode in [ProxyMode::Direct, ProxyMode::System] {
            let cfg = NetworkConfig {
                proxy_mode: mode,
                force_http1: true,
                accept_invalid_certs: true,
                user_agent: UserAgentPreset::BrowserCompat,
                ..NetworkConfig::default()
            };
            assert!(HttpClient::new(&cfg).is_ok());
        }

        let manual = NetworkConfig {
            proxy_mode: ProxyMode::Manual,
            proxy_url: "proxy.exemplo.local:3128".to_owned(),
            proxy_username: "user".to_owned(),
            proxy_password: "secret".to_owned(),
            no_proxy: "localhost,127.0.0.1".to_owned(),
            ..NetworkConfig::default()
        };
        assert!(HttpClient::new(&manual).is_ok());

        let bad_ca = NetworkConfig {
            custom_ca_cert_path: Some(PathBuf::from("C:/caminho_inexistente/ca_corp.pem")),
            ..NetworkConfig::default()
        };
        assert!(HttpClient::new(&bad_ca).is_err());
    }

    #[test]
    fn http_client_fetches_200_304_and_classifies_407() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            for idx in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                match idx {
                    0 => {
                        let body = b"TILE-PNG";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nETag: \"abc\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(body);
                    }
                    1 => {
                        let resp = "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes());
                    }
                    _ => {
                        let resp = "HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes());
                    }
                }
            }
        });

        let client = HttpClient::new(&NetworkConfig {
            proxy_mode: ProxyMode::Direct,
            ..NetworkConfig::default()
        })
        .unwrap();
        let url = format!("http://{addr}/0/0/0.png");

        let ok = client.get_blocking(&url, None).unwrap();
        assert_eq!(ok.status, 200);
        assert_eq!(ok.etag.as_deref(), Some("\"abc\""));
        assert_eq!(ok.body, b"TILE-PNG");

        let not_mod = client.get_blocking(&url, Some("\"abc\"")).unwrap();
        assert_eq!(not_mod.status, 304);

        let err = client.get_blocking(&url, None).unwrap_err();
        assert_eq!(err.kind, HttpErrorKind::ProxyAuth);

        server.join().unwrap();
    }

    fn read_request_headers(stream: &mut std::net::TcpStream) -> String {
        let mut raw = Vec::with_capacity(1024);
        let mut chunk = [0u8; 512];
        while let Ok(n) = stream.read(&mut chunk) {
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..n]);
            if raw.windows(4).any(|w| w == b"\r\n\r\n") || raw.len() >= 8192 {
                break;
            }
        }
        String::from_utf8_lossy(&raw).into_owned()
    }

    fn extract_user_agent(req_txt: &str) -> Option<String> {
        req_txt.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("user-agent")
                .then(|| value.trim().to_owned())
        })
    }

    #[test]
    fn http_client_retries_403_with_browser_ua_and_remembers_preference() {
        use std::sync::atomic::AtomicUsize;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let server = thread::spawn(move || {
            for idx in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_request_headers(&mut stream);
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let ua = extract_user_agent(&req).unwrap_or_default();
                if ua.starts_with("Mozilla/5.0") {
                    let body = if idx <= 1 { b"OK-1" } else { b"OK-2" };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let resp =
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });

        let client = HttpClient::new(&NetworkConfig {
            proxy_mode: ProxyMode::Direct,
            backend: HttpBackend::Reqwest,
            user_agent: UserAgentPreset::RustMaps,
            ..NetworkConfig::default()
        })
        .unwrap();
        let url = format!("http://{addr}/tile/0/0/0.jpg");

        let r1 = client.get_blocking(&url, None).unwrap();
        assert_eq!(r1.status, 200);
        assert_eq!(r1.body, b"OK-1");

        let r2 = client.get_blocking(&url, None).unwrap();
        assert_eq!(r2.status, 200);
        assert_eq!(r2.body, b"OK-2");

        server.join().unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn http_client_does_not_loop_when_403_persists_with_browser_ua() {
        use std::sync::atomic::AtomicUsize;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_request_headers(&mut stream);
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let resp =
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let client_rm = HttpClient::new(&NetworkConfig {
            proxy_mode: ProxyMode::Direct,
            backend: HttpBackend::Reqwest,
            user_agent: UserAgentPreset::RustMaps,
            ..NetworkConfig::default()
        })
        .unwrap();
        let url = format!("http://{addr}/tile/0/0/0.jpg");

        let r_rm = client_rm.get_blocking(&url, None).unwrap();
        assert_eq!(r_rm.status, 403);
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        let client_browser = HttpClient::new(&NetworkConfig {
            proxy_mode: ProxyMode::Direct,
            backend: HttpBackend::Reqwest,
            user_agent: UserAgentPreset::BrowserCompat,
            ..NetworkConfig::default()
        })
        .unwrap();
        let r_br = client_browser.get_blocking(&url, None).unwrap();
        assert_eq!(r_br.status, 403);
        assert_eq!(hits.load(Ordering::SeqCst), 3);

        server.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn winhttp_retries_403_with_browser_ua_override() {
        use std::sync::atomic::AtomicUsize;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_request_headers(&mut stream);
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let ua = extract_user_agent(&req).unwrap_or_default();
                if ua.starts_with("Mozilla/5.0") {
                    let body = b"WINHTTP-OK";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let resp =
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });

        let client = HttpClient::new(&NetworkConfig {
            proxy_mode: ProxyMode::Direct,
            backend: HttpBackend::WinHttp,
            user_agent: UserAgentPreset::RustMaps,
            ..NetworkConfig::default()
        })
        .unwrap();
        let url = format!("http://{addr}/tile/0/0/0.jpg");
        let resp = client.get_blocking(&url, None).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"WINHTTP-OK");
        assert_eq!(resp.backend_used, "WinHTTP");

        server.join().unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn diagnostic_suggestion_identifies_wayback_only_403() {
        let items = vec![
            ConnectivityCheckItem {
                name: "Esri Satélite (World Imagery)".to_owned(),
                url: "https://services.arcgisonline.com/...".to_owned(),
                ok: true,
                detail: "HTTP 200".to_owned(),
                latency_ms: 40,
                backend: Some("WinHTTP".to_owned()),
                error_kind: None,
            },
            ConnectivityCheckItem {
                name: "Esri Wayback (Imagens Históricas)".to_owned(),
                url: "https://wayback.maptiles.arcgis.com/arcgis/rest/services/World_Imagery/WMTS/1.0.0/default028mm/MapServer/tile/10/0/0/0".to_owned(),
                ok: false,
                detail: "Servidor/proxy retornou HTTP 403".to_owned(),
                latency_ms: 35,
                backend: Some("WinHTTP".to_owned()),
                error_kind: Some(HttpErrorKind::HttpStatus(403)),
            },
        ];

        let suggestion = build_diagnostic_suggestion(&items, &NetworkConfig::default())
            .expect("deve gerar sugestão para bloqueio parcial do Wayback");
        assert!(suggestion.contains("wayback.maptiles.arcgis.com"));
        assert!(suggestion.contains("User-Agent"));
        assert!(suggestion.contains("EOX Sentinel-2"));
    }

    #[test]
    fn diagnostic_suggestion_generic_when_all_403() {
        let items = vec![
            ConnectivityCheckItem {
                name: "Esri Satélite (World Imagery)".to_owned(),
                url: "https://services.arcgisonline.com/...".to_owned(),
                ok: false,
                detail: "HTTP 403".to_owned(),
                latency_ms: 20,
                backend: Some("WinHTTP".to_owned()),
                error_kind: Some(HttpErrorKind::HttpStatus(403)),
            },
            ConnectivityCheckItem {
                name: "Esri Wayback (Imagens Históricas)".to_owned(),
                url: "https://wayback.maptiles.arcgis.com/...".to_owned(),
                ok: false,
                detail: "HTTP 403".to_owned(),
                latency_ms: 25,
                backend: Some("WinHTTP".to_owned()),
                error_kind: Some(HttpErrorKind::HttpStatus(403)),
            },
        ];

        let suggestion = build_diagnostic_suggestion(&items, &NetworkConfig::default())
            .expect("deve gerar sugestão genérica para 403");
        assert!(suggestion.contains("Compatível com navegador"));
        assert!(!suggestion.contains("wayback.maptiles.arcgis.com"));
    }

    fn extract_header(req_txt: &str, header_name: &str) -> Option<String> {
        req_txt.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case(header_name)
                .then(|| value.trim().to_owned())
        })
    }

    #[test]
    fn extra_browser_headers_applies_accept_language_and_arcgis_referer() {
        assert_eq!(
            extra_browser_headers_for_url(
                "https://wayback.maptiles.arcgis.com/arcgis/rest/services/World_Imagery/tile/10/0/0/0",
                false
            ),
            (None, None)
        );
        assert_eq!(
            extra_browser_headers_for_url(
                "https://wayback.maptiles.arcgis.com/arcgis/rest/services/World_Imagery/tile/10/0/0/0",
                true
            ),
            (
                Some("pt-BR,pt;q=0.9,en-US;q=0.8,en;q=0.7"),
                Some("https://livingatlas.arcgis.com/")
            )
        );
        assert_eq!(
            extra_browser_headers_for_url(
                "https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless-2024_3857/default/GoogleMapsCompatible/0/0/0.jpg",
                true
            ),
            (Some("pt-BR,pt;q=0.9,en-US;q=0.8,en;q=0.7"), None)
        );
    }

    #[test]
    fn http_client_403_retry_sends_accept_language_in_reqwest_and_winhttp() {
        use std::sync::atomic::AtomicUsize;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        #[cfg(windows)]
        let expected_conns = 4;
        #[cfg(not(windows))]
        let expected_conns = 2;

        let server = thread::spawn(move || {
            for _ in 0..expected_conns {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_request_headers(&mut stream);
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let ua = extract_user_agent(&req).unwrap_or_default();
                let lang = extract_header(&req, "accept-language").unwrap_or_default();
                if ua.starts_with("Mozilla/5.0") && lang.contains("pt-BR") {
                    let body = b"OK-LANG";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let resp =
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });

        let reqwest_client = HttpClient::new(&NetworkConfig {
            proxy_mode: ProxyMode::Direct,
            backend: HttpBackend::Reqwest,
            user_agent: UserAgentPreset::RustMaps,
            ..NetworkConfig::default()
        })
        .unwrap();
        let url = format!("http://{addr}/tile/0/0/0.jpg");
        let r_req = reqwest_client.get_blocking(&url, None).unwrap();
        assert_eq!(r_req.status, 200);
        assert_eq!(r_req.body, b"OK-LANG");

        #[cfg(windows)]
        {
            let winhttp_client = HttpClient::new(&NetworkConfig {
                proxy_mode: ProxyMode::Direct,
                backend: HttpBackend::WinHttp,
                user_agent: UserAgentPreset::RustMaps,
                ..NetworkConfig::default()
            })
            .unwrap();
            let r_win = winhttp_client.get_blocking(&url, None).unwrap();
            assert_eq!(r_win.status, 200);
            assert_eq!(r_win.body, b"OK-LANG");
            assert_eq!(r_win.backend_used, "WinHTTP");
            assert!(winhttp_client.has_browser_winhttp_session());
        }

        server.join().unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), expected_conns);
    }

    #[test]
    fn summarize_forbidden_detail_extracts_server_html_title_and_truncates() {
        let html = b"<html><head><title>Acesso Bloqueado \xe2\x80\x94 Proxy Corporativo</title></head><body><h1>403</h1></body></html>";
        let summary = summarize_forbidden_detail(Some("FortiGuard"), html)
            .expect("deve extrair resumo de 403");
        assert!(summary.contains("FortiGuard"));
        assert!(summary.contains("Acesso Bloqueado"));
        assert!(!summary.contains('<'));

        let long_text = "A".repeat(220);
        let long_summary = summarize_forbidden_detail(None, long_text.as_bytes())
            .expect("deve truncar texto longo");
        assert!(long_summary.chars().count() <= 125);
        assert!(long_summary.ends_with('…'));

        let styled_html = b"<html><head><style>body{color:red}</style><script>alert(1)</script></head><body><p>Acesso negado pela politica</p></body></html>";
        let clean =
            summarize_forbidden_detail(None, styled_html).expect("deve limpar style/script e tags");
        assert!(clean.contains("Acesso negado pela politica"));
        assert!(!clean.contains("color:red"));
        assert!(!clean.contains("alert(1)"));
    }

    #[test]
    fn http_client_captures_server_header_on_403_in_reqwest_and_winhttp() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        #[cfg(windows)]
        let expected_conns = 2;
        #[cfg(not(windows))]
        let expected_conns = 1;

        let server = thread::spawn(move || {
            for _ in 0..expected_conns {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_request_headers(&mut stream);
                let body =
                    b"<html><head><title>URL Blocked</title></head><body>Forbidden</body></html>";
                let resp = format!(
                    "HTTP/1.1 403 Forbidden\r\nServer: Zscaler\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            }
        });

        let url = format!("http://{addr}/tile/10/0/0/0");
        let reqwest_client = HttpClient::new(&NetworkConfig {
            proxy_mode: ProxyMode::Direct,
            backend: HttpBackend::Reqwest,
            user_agent: UserAgentPreset::BrowserCompat,
            ..NetworkConfig::default()
        })
        .unwrap();
        let r_req = reqwest_client.get_blocking(&url, None).unwrap();
        assert_eq!(r_req.status, 403);
        assert_eq!(r_req.server_header.as_deref(), Some("Zscaler"));
        let sum_req = summarize_forbidden_detail(r_req.server_header.as_deref(), &r_req.body)
            .expect("resumo 403 reqwest");
        assert!(sum_req.contains("Zscaler"));
        assert!(sum_req.contains("URL Blocked"));

        #[cfg(windows)]
        {
            let winhttp_client = HttpClient::new(&NetworkConfig {
                proxy_mode: ProxyMode::Direct,
                backend: HttpBackend::WinHttp,
                user_agent: UserAgentPreset::BrowserCompat,
                ..NetworkConfig::default()
            })
            .unwrap();
            let r_win = winhttp_client.get_blocking(&url, None).unwrap();
            assert_eq!(r_win.status, 403);
            assert_eq!(r_win.server_header.as_deref(), Some("Zscaler"));
            let sum_win = summarize_forbidden_detail(r_win.server_header.as_deref(), &r_win.body)
                .expect("resumo 403 winhttp");
            assert!(sum_win.contains("Zscaler"));
            assert!(sum_win.contains("URL Blocked"));
        }

        server.join().unwrap();
    }
}
