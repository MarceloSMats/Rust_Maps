#![allow(unsafe_code)]
//! Cliente HTTP nativo do Windows (`WinHTTP`) com suporte automático a proxy `PAC`/`WPAD`,
//! autenticação corporativa `Active Directory` (`Negotiate`/`Kerberos`/`NTLM`), e `Schannel` TLS.

use crate::http::{HttpError, HttpErrorKind, HttpResponse, NetworkConfig, ProxyMode};
use std::ffi::c_void;
use std::ptr;
use windows::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows::Win32::Networking::WinHttp::{
    SECURITY_FLAG_IGNORE_CERT_CN_INVALID, SECURITY_FLAG_IGNORE_CERT_DATE_INVALID,
    SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE, SECURITY_FLAG_IGNORE_UNKNOWN_CA,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_ACCESS_TYPE_NAMED_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ADDREQ_FLAG_ADD,
    WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_AUTH_SCHEME_BASIC, WINHTTP_AUTH_SCHEME_DIGEST,
    WINHTTP_AUTH_SCHEME_NEGOTIATE, WINHTTP_AUTH_SCHEME_NTLM, WINHTTP_AUTH_TARGET_PROXY,
    WINHTTP_AUTOLOGON_SECURITY_LEVEL_LOW, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG,
    WINHTTP_DECOMPRESSION_FLAG_DEFLATE, WINHTTP_DECOMPRESSION_FLAG_GZIP, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_OPTION_DECOMPRESSION,
    WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS, WINHTTP_OPTION_SECURITY_FLAGS,
    WINHTTP_PROTOCOL_FLAG_HTTP2, WINHTTP_QUERY_ETAG, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_SERVER, WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders, WinHttpCloseHandle,
    WinHttpConnect, WinHttpGetIEProxyConfigForCurrentUser, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryAuthSchemes, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetCredentials, WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

const MAX_RESPONSE_BODY_BYTES: usize = 64 * 1024 * 1024;
const READ_CHUNK_BYTES: usize = 16 * 1024;

/// Instantâneo da configuração de proxy do usuário atual no Windows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SystemProxySnapshot {
    pub auto_detect: bool,
    pub auto_config_url: Option<String>,
    pub proxy_server: Option<String>,
    pub proxy_bypass: Option<String>,
}

impl SystemProxySnapshot {
    /// Indica se o sistema usa configuração que o `reqwest` padrão não resolve sozinho
    /// (WPAD, script `.pac`, ou `ProxyServer` com mapeamento por protocolo).
    pub(crate) fn has_complex_proxy(&self) -> bool {
        self.auto_detect
            || self.auto_config_url.is_some()
            || self
                .proxy_server
                .as_deref()
                .is_some_and(|s| s.contains('='))
    }

    /// Resumo legível em PT-BR para exibição nas configurações.
    pub(crate) fn summary_pt_br(&self) -> String {
        let mut parts = Vec::new();
        if let Some(url) = &self.auto_config_url {
            parts.push(format!("Script PAC: {url}"));
        }
        if let Some(srv) = &self.proxy_server {
            parts.push(format!("Proxy fixo: {srv}"));
        }
        if self.auto_detect {
            parts.push("Detecção automática (WPAD)".to_owned());
        }
        if parts.is_empty() {
            "Conexão direta (sem proxy configurado no Windows)".to_owned()
        } else {
            parts.join(" • ")
        }
    }
}

/// Lê a configuração de proxy do usuário atual no Windows (`WinHttpGetIEProxyConfigForCurrentUser`).
pub(crate) fn detect_windows_system_proxy() -> SystemProxySnapshot {
    let mut ie_cfg = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // SAFETY: `ie_cfg` é uma struct Win32 válida alocada na stack; os ponteiros
    // retornados pelo Windows são lidos e liberados imediatamente com `GlobalFree`.
    let res = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&raw mut ie_cfg) };
    if res.is_err() {
        return SystemProxySnapshot::default();
    }

    let auto_config_url = pwstr_to_option_and_free(ie_cfg.lpszAutoConfigUrl);
    let proxy_server = pwstr_to_option_and_free(ie_cfg.lpszProxy);
    let proxy_bypass = pwstr_to_option_and_free(ie_cfg.lpszProxyBypass);

    SystemProxySnapshot {
        auto_detect: ie_cfg.fAutoDetect.as_bool(),
        auto_config_url,
        proxy_server,
        proxy_bypass,
    }
}

fn pwstr_to_option_and_free(ptr: windows::core::PWSTR) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `ptr` foi retornado não-nulo por `WinHttpGetIEProxyConfigForCurrentUser`
    // como string UTF-16 terminada em nulo alocada via `GlobalAlloc`.
    let text = unsafe { ptr.to_string() }.ok();
    // SAFETY: O chamador deve liberar os campos PWSTR não-nulos com `GlobalFree`.
    let _ = unsafe { GlobalFree(Some(HGLOBAL(ptr.0.cast()))) };
    text.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` é um handle `HINTERNET` válido que não foi fechado ainda.
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// Opções por requisição para o motor `WinHTTP`.
pub(crate) struct WinHttpRequestOpts<'a> {
    pub proxy_username: &'a str,
    pub proxy_password: &'a str,
    pub accept_invalid_certs: bool,
    pub user_agent_override: Option<&'a str>,
    pub accept_language: Option<&'a str>,
    pub referer: Option<&'a str>,
}

/// Sessão compartilhada e thread-safe do `WinHTTP` (mantém pool de conexões e cache de PAC).
pub(crate) struct WinHttpSession {
    handle: WinHttpHandle,
    default_proxy_creds: Option<(String, String)>,
}

// SAFETY: Um handle de sessão `HINTERNET` criado com `WinHttpOpen` (modo síncrono)
// é documentado pela Microsoft como seguro para uso concorrente entre threads.
unsafe impl Send for WinHttpSession {}
// SAFETY: Vide acima; múltiplas threads podem abrir conexões independentes a partir da sessão.
unsafe impl Sync for WinHttpSession {}

impl WinHttpSession {
    /// Cria uma nova sessão `WinHTTP` configurada segundo `cfg`.
    pub(crate) fn new(cfg: &NetworkConfig, user_agent: &str) -> Result<Self, String> {
        let ua_w = to_wide_null(user_agent);
        let env_proxy = env_http_proxy();

        let mut default_proxy_creds = None;
        let (access_type, proxy_w, bypass_w) = match cfg.proxy_mode {
            ProxyMode::Direct => (WINHTTP_ACCESS_TYPE_NO_PROXY, None, None),
            ProxyMode::Manual => {
                let (proxy, creds) = parse_proxy_host_and_creds(cfg.proxy_url.trim());
                default_proxy_creds = creds;
                if proxy.is_empty() {
                    (WINHTTP_ACCESS_TYPE_NO_PROXY, None, None)
                } else {
                    let bypass = format_winhttp_bypass(&cfg.no_proxy);
                    (
                        WINHTTP_ACCESS_TYPE_NAMED_PROXY,
                        Some(to_wide_null(&proxy)),
                        bypass.map(|b| to_wide_null(&b)),
                    )
                }
            }
            ProxyMode::System => {
                if let Some(env_info) = env_proxy {
                    default_proxy_creds = env_info.creds;
                    (
                        WINHTTP_ACCESS_TYPE_NAMED_PROXY,
                        Some(to_wide_null(&env_info.proxy)),
                        env_info.bypass.map(|b| to_wide_null(&b)),
                    )
                } else {
                    (WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None)
                }
            }
        };

        let proxy_pcw = proxy_w
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR::from_raw(v.as_ptr()));
        let bypass_pcw = bypass_w
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR::from_raw(v.as_ptr()));

        // SAFETY: Todos os ponteiros UTF-16 terminam em nulo e permanecem vivos durante a chamada.
        let mut raw = unsafe {
            WinHttpOpen(
                PCWSTR::from_raw(ua_w.as_ptr()),
                access_type,
                proxy_pcw,
                bypass_pcw,
                0,
            )
        };

        if raw.is_null() && access_type == WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY {
            // Fallback para Windows legado caso AUTOMATIC_PROXY não esteja disponível.
            // SAFETY: Mesmos parâmetros válidos com `WINHTTP_ACCESS_TYPE_DEFAULT_PROXY`.
            raw = unsafe {
                WinHttpOpen(
                    PCWSTR::from_raw(ua_w.as_ptr()),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                )
            };
        }

        if raw.is_null() {
            let err = windows::core::Error::from_thread();
            return Err(format!("Falha ao inicializar WinHTTP: {err}"));
        }

        let handle = WinHttpHandle(raw);
        configure_session_options(handle.0, cfg);

        Ok(Self {
            handle,
            default_proxy_creds,
        })
    }

    /// Executa um `GET` síncrono usando a sessão `WinHTTP`.
    pub(crate) fn get(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        opts: &WinHttpRequestOpts<'_>,
    ) -> Result<HttpResponse, HttpError> {
        let parsed = parse_http_url(url)?;
        let host_w = to_wide_null(&parsed.host);
        let path_w = to_wide_null(&parsed.path_and_query);
        let verb_w = to_wide_null("GET");

        // SAFETY: `self.handle.0` e `host_w` são válidos durante a chamada.
        let conn_raw = unsafe {
            WinHttpConnect(
                self.handle.0,
                PCWSTR::from_raw(host_w.as_ptr()),
                parsed.port,
                0,
            )
        };
        if conn_raw.is_null() {
            return Err(map_winhttp_error(
                &windows::core::Error::from_thread(),
                "ao conectar",
            ));
        }
        let conn = WinHttpHandle(conn_raw);

        let flags = if parsed.is_https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };

        // SAFETY: `conn.0`, `verb_w` e `path_w` são válidos; `ppwszaccepttypes` nulo usa padrão.
        let req_raw = unsafe {
            WinHttpOpenRequest(
                conn.0,
                PCWSTR::from_raw(verb_w.as_ptr()),
                PCWSTR::from_raw(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                ptr::null(),
                flags,
            )
        };
        if req_raw.is_null() {
            return Err(map_winhttp_error(
                &windows::core::Error::from_thread(),
                "ao abrir requisição",
            ));
        }
        let req = WinHttpHandle(req_raw);

        let autologon = WINHTTP_AUTOLOGON_SECURITY_LEVEL_LOW;
        // SAFETY: `req.0` é um handle de requisição válido.
        let _ = unsafe {
            WinHttpSetOption(
                Some(req.0),
                WINHTTP_OPTION_AUTOLOGON_POLICY,
                Some(&autologon.to_ne_bytes()),
            )
        };

        if opts.accept_invalid_certs && parsed.is_https {
            let sec_flags = SECURITY_FLAG_IGNORE_UNKNOWN_CA
                | SECURITY_FLAG_IGNORE_CERT_CN_INVALID
                | SECURITY_FLAG_IGNORE_CERT_DATE_INVALID
                | SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE;
            // SAFETY: `sec_flags` é um `u32` válido para `WINHTTP_OPTION_SECURITY_FLAGS`.
            let _ = unsafe {
                WinHttpSetOption(
                    Some(req.0),
                    WINHTTP_OPTION_SECURITY_FLAGS,
                    Some(&sec_flags.to_ne_bytes()),
                )
            };
        }

        let mut headers_txt = String::from("Accept: */*\r\n");
        if let Some(ua) = opts.user_agent_override {
            headers_txt.push_str("User-Agent: ");
            headers_txt.push_str(ua);
            headers_txt.push_str("\r\n");
        }
        if let Some(lang) = opts.accept_language {
            headers_txt.push_str("Accept-Language: ");
            headers_txt.push_str(lang);
            headers_txt.push_str("\r\n");
        }
        if let Some(referer) = opts.referer {
            headers_txt.push_str("Referer: ");
            headers_txt.push_str(referer);
            headers_txt.push_str("\r\n");
        }
        if let Some(tag) = if_none_match {
            headers_txt.push_str("If-None-Match: ");
            headers_txt.push_str(tag);
            headers_txt.push_str("\r\n");
        }
        let headers_w: Vec<u16> = headers_txt.encode_utf16().collect();
        // SAFETY: `req.0` é válido e `headers_w` tem exatamente o tamanho passado em slice.
        let _ = unsafe {
            WinHttpAddRequestHeaders(
                req.0,
                &headers_w,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        };

        send_and_receive(req.0)?;
        let mut status = query_status_code(req.0)?;

        let (effective_user, effective_pass): (&str, &str) =
            if !opts.proxy_username.trim().is_empty() {
                (opts.proxy_username, opts.proxy_password)
            } else if let Some((u, p)) = &self.default_proxy_creds {
                (u.as_str(), p.as_str())
            } else {
                ("", "")
            };

        if status == 407 && !effective_user.trim().is_empty() {
            let mut supported = 0u32;
            let mut first = 0u32;
            let mut target = 0u32;
            // SAFETY: `req.0` recebeu resposta 407 e os ponteiros são locais na stack.
            if unsafe {
                WinHttpQueryAuthSchemes(req.0, &raw mut supported, &raw mut first, &raw mut target)
            }
            .is_ok()
                && target == WINHTTP_AUTH_TARGET_PROXY
                && let Some(scheme) = pick_auth_scheme(supported, first)
            {
                let user_w = to_wide_null(effective_user);
                let pass_w = to_wide_null(effective_pass);
                // SAFETY: `req.0`, `user_w` e `pass_w` são válidos e terminados em nulo.
                if unsafe {
                    WinHttpSetCredentials(
                        req.0,
                        WINHTTP_AUTH_TARGET_PROXY,
                        scheme,
                        PCWSTR::from_raw(user_w.as_ptr()),
                        PCWSTR::from_raw(pass_w.as_ptr()),
                        ptr::null_mut(),
                    )
                }
                .is_ok()
                {
                    let _ = read_all_body(req.0, 256 * 1024);
                    send_and_receive(req.0)?;
                    status = query_status_code(req.0)?;
                }
            }
        }

        if status == 407 {
            return Err(HttpError::new(
                HttpErrorKind::ProxyAuth,
                "Proxy corporativo exigiu autenticação (HTTP 407). Informe usuário e senha do proxy nas configurações de rede.",
            ));
        }

        let etag = query_string_header(req.0, WINHTTP_QUERY_ETAG);
        let server_header = query_string_header(req.0, WINHTTP_QUERY_SERVER);
        let body = if status == 304 {
            Vec::new()
        } else {
            read_all_body(req.0, MAX_RESPONSE_BODY_BYTES)?
        };

        Ok(HttpResponse {
            status,
            etag,
            server_header,
            body,
            backend_used: "WinHTTP",
        })
    }
}

fn configure_session_options(session: *mut c_void, cfg: &NetworkConfig) {
    let timeout_ms = i32::try_from(cfg.timeout_secs.clamp(5, 120) * 1000).unwrap_or(20_000);
    // SAFETY: `session` é uma sessão WinHTTP válida.
    let _ = unsafe { WinHttpSetTimeouts(session, timeout_ms, timeout_ms, timeout_ms, timeout_ms) };

    let decompression = WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE;
    // SAFETY: `decompression` é um `u32` na stack passado como slice de 4 bytes.
    let _ = unsafe {
        WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_DECOMPRESSION,
            Some(&decompression.to_ne_bytes()),
        )
    };

    let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
    // SAFETY: `redirect_policy` é um `u32` na stack passado como slice de 4 bytes.
    let _ = unsafe {
        WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&redirect_policy.to_ne_bytes()),
        )
    };

    let autologon = WINHTTP_AUTOLOGON_SECURITY_LEVEL_LOW;
    // SAFETY: `autologon` é um `u32` na stack passado como slice de 4 bytes.
    let _ = unsafe {
        WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_AUTOLOGON_POLICY,
            Some(&autologon.to_ne_bytes()),
        )
    };

    if !cfg.force_http1 {
        let http2 = WINHTTP_PROTOCOL_FLAG_HTTP2;
        // SAFETY: `http2` é um `u32` na stack passado como slice de 4 bytes.
        let _ = unsafe {
            WinHttpSetOption(
                Some(session),
                WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL,
                Some(&http2.to_ne_bytes()),
            )
        };
    }
}

fn send_and_receive(req: *mut c_void) -> Result<(), HttpError> {
    // SAFETY: `req` é um handle `WinHttpOpenRequest` válido.
    unsafe { WinHttpSendRequest(req, None, None, 0, 0, 0) }
        .map_err(|e| map_winhttp_error(&e, "ao enviar requisição"))?;
    // SAFETY: `WinHttpSendRequest` concluiu com sucesso.
    unsafe { WinHttpReceiveResponse(req, ptr::null_mut()) }
        .map_err(|e| map_winhttp_error(&e, "ao aguardar resposta"))?;
    Ok(())
}

fn query_status_code(req: *mut c_void) -> Result<u16, HttpError> {
    let mut code = 0u32;
    let mut len = u32::try_from(size_of::<u32>()).unwrap_or(4);
    // SAFETY: `code` é um `u32` (4 bytes) compatível com `WINHTTP_QUERY_FLAG_NUMBER`.
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut code).cast()),
            &raw mut len,
            ptr::null_mut(),
        )
    }
    .map_err(|e| map_winhttp_error(&e, "ao ler status HTTP"))?;
    Ok(u16::try_from(code).unwrap_or(0))
}

fn query_string_header(req: *mut c_void, query_flag: u32) -> Option<String> {
    let mut len = 0u32;
    // SAFETY: Primeira chamada com buffer `None` apenas consulta o tamanho necessário em bytes.
    let _ = unsafe {
        WinHttpQueryHeaders(
            req,
            query_flag,
            PCWSTR::null(),
            None,
            &raw mut len,
            ptr::null_mut(),
        )
    };
    if !(2..=4096).contains(&len) {
        return None;
    }
    let words = (len as usize).div_ceil(2);
    let mut buf = vec![0u16; words];
    // SAFETY: `buf` possui capacidade exata em bytes >= `len`.
    unsafe {
        WinHttpQueryHeaders(
            req,
            query_flag,
            PCWSTR::null(),
            Some(buf.as_mut_ptr().cast()),
            &raw mut len,
            ptr::null_mut(),
        )
    }
    .ok()?;
    let used_words = (len as usize) / 2;
    let slice = buf.get(..used_words).unwrap_or(&buf);
    let s = String::from_utf16_lossy(slice)
        .trim_end_matches('\0')
        .trim()
        .to_owned();
    (!s.is_empty()).then_some(s)
}

fn read_all_body(req: *mut c_void, max_bytes: usize) -> Result<Vec<u8>, HttpError> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; READ_CHUNK_BYTES];
    loop {
        let mut read_len = 0u32;
        let to_read = u32::try_from(buf.len()).unwrap_or(16_384);
        // SAFETY: `buf` tem pelo menos `to_read` bytes válidos e `read_len` é local.
        unsafe { WinHttpReadData(req, buf.as_mut_ptr().cast(), to_read, &raw mut read_len) }
            .map_err(|e| map_winhttp_error(&e, "ao ler corpo da resposta"))?;
        if read_len == 0 {
            break;
        }
        let n = read_len as usize;
        if out.len().saturating_add(n) > max_bytes {
            return Err(HttpError::new(
                HttpErrorKind::Other,
                "Resposta HTTP excedeu o limite máximo de 64 MB.",
            ));
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

const fn pick_auth_scheme(supported: u32, first: u32) -> Option<u32> {
    let candidates = [
        WINHTTP_AUTH_SCHEME_NEGOTIATE.0,
        WINHTTP_AUTH_SCHEME_NTLM.0,
        WINHTTP_AUTH_SCHEME_DIGEST,
        WINHTTP_AUTH_SCHEME_BASIC.0,
    ];
    let mut i = 0;
    while i < candidates.len() {
        if (supported & candidates[i]) != 0 {
            return Some(candidates[i]);
        }
        i += 1;
    }
    if first != 0 { Some(first) } else { None }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn parse_proxy_host_and_creds(raw: &str) -> (String, Option<(String, String)>) {
    let trimmed = raw.trim();
    let without_scheme = if let Some(rest) = trimmed.strip_prefix("http://") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        rest
    } else {
        trimmed
    };
    let cleaned = without_scheme.trim_end_matches('/');
    if let Some((auth, host_port)) = cleaned.rsplit_once('@') {
        let (user, pass) = auth.split_once(':').unwrap_or((auth, ""));
        let creds = (!user.is_empty()).then(|| (user.to_owned(), pass.to_owned()));
        (host_port.to_owned(), creds)
    } else {
        (cleaned.to_owned(), None)
    }
}

fn format_winhttp_bypass(no_proxy: &str) -> Option<String> {
    let items: Vec<&str> = no_proxy
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if items.is_empty() {
        return None;
    }
    let mut joined = items.join(";");
    if !items.iter().any(|s| s.eq_ignore_ascii_case("<local>")) {
        joined.push_str(";<local>");
    }
    Some(joined)
}

struct EnvProxyInfo {
    proxy: String,
    creds: Option<(String, String)>,
    bypass: Option<String>,
}

fn env_http_proxy() -> Option<EnvProxyInfo> {
    let raw = [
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
    .filter(|v| !v.is_empty())?;

    if raw.to_ascii_lowercase().starts_with("socks") {
        return None;
    }
    let (proxy, creds) = parse_proxy_host_and_creds(&raw);
    if proxy.is_empty() {
        return None;
    }
    let bypass = std::env::var("NO_PROXY")
        .or_else(|_| std::env::var("no_proxy"))
        .ok()
        .and_then(|v| format_winhttp_bypass(&v));
    Some(EnvProxyInfo {
        proxy,
        creds,
        bypass,
    })
}

struct ParsedHttpUrl {
    is_https: bool,
    host: String,
    port: u16,
    path_and_query: String,
}

fn parse_http_url(url: &str) -> Result<ParsedHttpUrl, HttpError> {
    let trimmed = url.trim();
    let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(HttpError::new(
            HttpErrorKind::Other,
            format!("URL inválida ou esquema não suportado: {trimmed}"),
        ));
    };

    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_owned()),
        None => (rest, "/".to_owned()),
    };
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let default_port = if is_https { 443 } else { 80 };

    let (host, port) = if let Some(stripped) = host_port.strip_prefix('[') {
        let end = stripped.find(']').ok_or_else(|| {
            HttpError::new(HttpErrorKind::Other, format!("Host IPv6 inválido em {url}"))
        })?;
        let h = &stripped[..end];
        let after = &stripped[end + 1..];
        let p = if let Some(p_str) = after.strip_prefix(':') {
            p_str.parse::<u16>().unwrap_or(default_port)
        } else {
            default_port
        };
        (h.to_owned(), p)
    } else if let Some((h, p_str)) = host_port.rsplit_once(':') {
        let p = p_str.parse::<u16>().map_err(|_| {
            HttpError::new(HttpErrorKind::Other, format!("Porta inválida em {url}"))
        })?;
        (h.to_owned(), p)
    } else {
        (host_port.to_owned(), default_port)
    };

    if host.is_empty() {
        return Err(HttpError::new(
            HttpErrorKind::Other,
            format!("Host vazio na URL: {url}"),
        ));
    }

    Ok(ParsedHttpUrl {
        is_https,
        host,
        port,
        path_and_query,
    })
}

fn map_winhttp_error(err: &windows::core::Error, context: &str) -> HttpError {
    #[allow(clippy::cast_sign_loss)]
    let raw = err.code().0 as u32;
    let code = if (raw & 0xFFFF_0000) == 0x8007_0000 {
        raw & 0xFFFF
    } else {
        raw
    };

    match code {
        12002 => HttpError::new(
            HttpErrorKind::Timeout,
            format!("Tempo limite esgotado {context} via WinHTTP (código 12002)."),
        ),
        12007 => HttpError::new(
            HttpErrorKind::Dns,
            format!("Não foi possível resolver o endereço (DNS) {context} (código 12007)."),
        ),
        12029..=12031 => HttpError::new(
            HttpErrorKind::Connect,
            format!("Falha de conexão com o servidor/proxy {context} (código {code})."),
        ),
        12037 | 12038 | 12044 | 12045 | 12057 | 12175 => HttpError::new(
            HttpErrorKind::Tls,
            format!(
                "Erro de certificado TLS/SSL {context} via WinHTTP (código {code}). Verifique a CA corporativa ou a opção TLS avançada."
            ),
        ),
        12166 | 12167 | 12178 | 12180 => HttpError::new(
            HttpErrorKind::Proxy,
            format!(
                "Falha ao resolver/contatar proxy automático (PAC/WPAD) {context} (código {code})."
            ),
        ),
        _ => HttpError::new(
            HttpErrorKind::Other,
            format!("Erro WinHTTP {context} (código {code}): {err}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn detect_system_proxy_does_not_panic() {
        let snap = detect_windows_system_proxy();
        let summary = snap.summary_pt_br();
        assert_ne!(summary, "");
    }

    #[test]
    fn parse_http_url_variants() {
        let u1 = parse_http_url("https://services.arcgisonline.com/a/b?x=1").unwrap();
        assert!(u1.is_https);
        assert_eq!(u1.host, "services.arcgisonline.com");
        assert_eq!(u1.port, 443);
        assert_eq!(u1.path_and_query, "/a/b?x=1");

        let u2 = parse_http_url("http://127.0.0.1:8080/tile.png").unwrap();
        assert!(!u2.is_https);
        assert_eq!(u2.host, "127.0.0.1");
        assert_eq!(u2.port, 8080);
        assert_eq!(u2.path_and_query, "/tile.png");
    }

    #[test]
    fn winhttp_direct_get_and_304() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            for idx in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req_buf = [0u8; 2048];
                let _ = stream.read(&mut req_buf);
                let req_txt = String::from_utf8_lossy(&req_buf);
                if idx == 0 {
                    let body = b"OK-TILE";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    assert!(req_txt.contains("If-None-Match: \"v1\""));
                    let resp = "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });

        let cfg = NetworkConfig {
            proxy_mode: ProxyMode::Direct,
            ..NetworkConfig::default()
        };
        let session = WinHttpSession::new(&cfg, "RustMaps-Test/1.0").unwrap();
        let opts = WinHttpRequestOpts {
            proxy_username: "",
            proxy_password: "",
            accept_invalid_certs: false,
            user_agent_override: None,
            accept_language: None,
            referer: None,
        };
        let url = format!("http://{addr}/tile/0/0/0.png");
        let res1 = session.get(&url, None, &opts).unwrap();
        assert_eq!(res1.status, 200);
        assert_eq!(res1.etag.as_deref(), Some("\"v1\""));
        assert_eq!(res1.body, b"OK-TILE");
        assert_eq!(res1.backend_used, "WinHTTP");

        let res2 = session.get(&url, Some("\"v1\""), &opts).unwrap();
        assert_eq!(res2.status, 304);
        assert_eq!(res2.body, [] as [u8; 0]);

        server.join().unwrap();
    }

    #[test]
    fn parse_proxy_host_and_creds_variants() {
        let (host, creds) = parse_proxy_host_and_creds("http://user:pass@proxy.corp:8080/");
        assert_eq!(host, "proxy.corp:8080");
        assert_eq!(creds, Some(("user".to_owned(), "pass".to_owned())));

        let (host2, creds2) = parse_proxy_host_and_creds("proxy.corp:3128");
        assert_eq!(host2, "proxy.corp:3128");
        assert_eq!(creds2, None);
    }
}
