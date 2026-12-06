//! Detecção e decodificação de codificação de texto (`UTF-8`, `Windows-1252` / `Latin-1`, `ISO-8859-15`, `UTF-16`).

use encoding_rs::{Encoding, ISO_8859_15, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use serde::{Deserialize, Serialize};

/// Codificações de texto suportadas na importação de `.dbf` (`.shp`) e `.csv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TextEncoding {
    #[default]
    Auto,
    Utf8,
    Windows1252,
    Iso8859_15,
    Utf16Le,
    Utf16Be,
}

impl TextEncoding {
    /// Lista de opções exibidas na interface do usuário.
    pub const ALL_CHOICES: &[Self] = &[
        Self::Auto,
        Self::Utf8,
        Self::Windows1252,
        Self::Iso8859_15,
        Self::Utf16Le,
        Self::Utf16Be,
    ];

    /// Rótulo legível em PT-BR.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automático",
            Self::Utf8 => "UTF-8",
            Self::Windows1252 => "Windows-1252 / Latin-1",
            Self::Iso8859_15 => "ISO-8859-15",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
        }
    }

    /// Interpreta o conteúdo de um arquivo `.cpg` (ex.: `UTF-8`, `ISO-8859-1`, `CP1252`, `65001`).
    #[must_use]
    pub fn from_cpg(text: &str) -> Option<Self> {
        let norm = text
            .trim()
            .trim_start_matches('\u{feff}')
            .to_ascii_uppercase();
        let compact: String = norm.chars().filter(char::is_ascii_alphanumeric).collect();

        match compact.as_str() {
            "UTF8" | "65001" | "UNICODEUTF8" => Some(Self::Utf8),
            "ISO88591" | "LATIN1" | "WINDOWS1252" | "CP1252" | "1252" | "ANSI" | "819" => {
                Some(Self::Windows1252)
            }
            "ISO885915" | "LATIN9" => Some(Self::Iso8859_15),
            "UTF16LE" | "1200" | "UCS2LE" => Some(Self::Utf16Le),
            "UTF16BE" | "1201" | "UCS2BE" => Some(Self::Utf16Be),
            _ => None,
        }
    }

    /// Resolve para uma codificação concreta do `encoding_rs`.
    #[must_use]
    pub const fn to_encoding_rs(self) -> &'static Encoding {
        match self {
            Self::Auto | Self::Utf8 => UTF_8,
            Self::Windows1252 => WINDOWS_1252,
            Self::Iso8859_15 => ISO_8859_15,
            Self::Utf16Le => UTF_16LE,
            Self::Utf16Be => UTF_16BE,
        }
    }
}

/// Detecta codificação provável a partir de bytes crus e sinaliza se há incerteza.
#[must_use]
pub fn detect_bytes_encoding(bytes: &[u8]) -> (TextEncoding, bool) {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return (TextEncoding::Utf8, false);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return (TextEncoding::Utf16Le, false);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return (TextEncoding::Utf16Be, false);
    }

    if let Ok(s) = std::str::from_utf8(bytes) {
        let _ = s;
        return (TextEncoding::Utf8, false);
    }

    (TextEncoding::Windows1252, true)
}

/// Decodifica bytes para `String` usando a codificação informada (ou detecção automática).
#[must_use]
pub fn decode_text(bytes: &[u8], encoding: TextEncoding) -> String {
    let resolved = match encoding {
        TextEncoding::Auto => detect_bytes_encoding(bytes).0,
        other => other,
    };
    let enc = resolved.to_encoding_rs();
    let (cow, _) = enc.decode_without_bom_handling(strip_bom(bytes, resolved));
    cow.into_owned()
}

fn strip_bom(bytes: &[u8], enc: TextEncoding) -> &[u8] {
    match enc {
        TextEncoding::Utf8 if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) => &bytes[3..],
        TextEncoding::Utf16Le if bytes.starts_with(&[0xFF, 0xFE]) => &bytes[2..],
        TextEncoding::Utf16Be if bytes.starts_with(&[0xFE, 0xFF]) => &bytes[2..],
        _ => bytes,
    }
}
