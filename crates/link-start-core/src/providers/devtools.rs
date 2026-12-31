use crate::model::{Action, IconSource, SearchItem};
use crate::provider::CommandProvider;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static UUID_COUNTER: AtomicU64 = AtomicU64::new(1);

const BASE64_TABLE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// 开发者高频效率工具动态 Provider（零外部依赖）。
///
/// 支持：
/// - `ts` / `now` / `时间戳`：当前秒/毫秒级 Unix 时间戳与 UTC ISO-8601 时间；
/// - `ts <数字>`：将 10 位秒或 13 位毫秒时间戳转为 UTC 日期时间；
/// - `uuid`：生成标准 UUID v4；
/// - `0x<hex>` / `hex <dec>` / `bin <dec>`：十进制 / 十六进制 / 二进制互转；
/// - `#RRGGBB`：十六进制颜色转 `rgb(r, g, b)`；
/// - `b64 <文本>` / `b64d <Base64>`：Base64 编解码；
/// - `url <文本>` / `urld <编码文本>`：URL 百分号编解码；
/// - `len <文本>`：统计字符数、UTF-8 字节数与词数。
pub struct DevToolsProvider;

impl CommandProvider for DevToolsProvider {
    fn id(&self) -> &str {
        "builtin.devtools"
    }

    fn dynamic_query(&self, query: &str) -> Vec<SearchItem> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let lower = trimmed.to_lowercase();

        if matches!(lower.as_str(), "ts" | "now" | "timestamp" | "时间戳") {
            return current_timestamp_items();
        }

        if let Some(rest) = strip_prefix_ci(trimmed, "ts ")
            .or_else(|| strip_prefix_ci(trimmed, "timestamp "))
        {
            if let Some(item) = parse_timestamp_item(rest.trim()) {
                return vec![item];
            }
        }

        if lower == "uuid" {
            let uuid = generate_uuid_v4();
            return vec![
                SearchItem::new(
                    format!("dev:uuid:{uuid}"),
                    uuid.clone(),
                    Action::CopyToClipboard(uuid),
                )
                .with_subtitle("UUID v4 · 回车复制到剪贴板")
                .with_icon(IconSource::Builtin("calculator".into()))
                .with_score(2_150),
            ];
        }

        if let Some(rest) = strip_prefix_ci(trimmed, "b64 ") {
            if !rest.is_empty() {
                let encoded = base64_encode(rest.as_bytes());
                return vec![
                    SearchItem::new(
                        format!("dev:b64e:{encoded}"),
                        encoded.clone(),
                        Action::CopyToClipboard(encoded),
                    )
                    .with_subtitle("Base64 编码结果 · 回车复制")
                    .with_icon(IconSource::Builtin("calculator".into()))
                    .with_score(2_160),
                ];
            }
        }

        if let Some(rest) = strip_prefix_ci(trimmed, "b64d ") {
            if let Some(bytes) = base64_decode(rest.trim()) {
                if let Ok(decoded) = String::from_utf8(bytes) {
                    return vec![
                        SearchItem::new(
                            format!("dev:b64d:{decoded}"),
                            decoded.clone(),
                            Action::CopyToClipboard(decoded),
                        )
                        .with_subtitle("Base64 解码结果（UTF-8）· 回车复制")
                        .with_icon(IconSource::Builtin("calculator".into()))
                        .with_score(2_160),
                    ];
                }
            }
        }

        if let Some(rest) = strip_prefix_ci(trimmed, "url ") {
            if !rest.is_empty() {
                let encoded = url_encode(rest);
                return vec![
                    SearchItem::new(
                        format!("dev:urle:{encoded}"),
                        encoded.clone(),
                        Action::CopyToClipboard(encoded),
                    )
                    .with_subtitle("URL 编码结果 · 回车复制")
                    .with_icon(IconSource::Builtin("calculator".into()))
                    .with_score(2_160),
                ];
            }
        }

        if let Some(rest) = strip_prefix_ci(trimmed, "urld ") {
            if let Some(decoded) = url_decode(rest.trim()) {
                return vec![
                    SearchItem::new(
                        format!("dev:urld:{decoded}"),
                        decoded.clone(),
                        Action::CopyToClipboard(decoded),
                    )
                    .with_subtitle("URL 解码结果 · 回车复制")
                    .with_icon(IconSource::Builtin("calculator".into()))
                    .with_score(2_160),
                ];
            }
        }

        if let Some(rest) = strip_prefix_ci(trimmed, "len ") {
            let chars = rest.chars().count();
            let bytes = rest.len();
            let words = rest.split_whitespace().count();
            let summary = format!("{chars} 字符 / {bytes} 字节 / {words} 词");
            return vec![
                SearchItem::new(
                    "dev:len",
                    summary.clone(),
                    Action::CopyToClipboard(chars.to_string()),
                )
                .with_subtitle(format!("文本统计（回车复制字符数 {chars}）"))
                .with_icon(IconSource::Builtin("calculator".into()))
                .with_score(2_140),
            ];
        }

        if let Some(hex_digits) = lower.strip_prefix("0x") {
            if !hex_digits.is_empty() {
                if let Ok(val) = u64::from_str_radix(hex_digits, 16) {
                    return number_conversion_items(val);
                }
            }
        }

        if let Some(rest) = strip_prefix_ci(trimmed, "hex ") {
            if let Ok(val) = rest.trim().parse::<u64>() {
                return number_conversion_items(val);
            }
        }

        if let Some(rest) = strip_prefix_ci(trimmed, "bin ") {
            if let Ok(val) = rest.trim().parse::<u64>() {
                return number_conversion_items(val);
            }
        }

        if let Some(rgb_item) = parse_hex_color(trimmed) {
            return vec![rgb_item];
        }

        Vec::new()
    }
}

fn strip_prefix_ci<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let prefix_len = prefix.len();
    if input.len() >= prefix_len
        && input.is_char_boundary(prefix_len)
        && input[..prefix_len].eq_ignore_ascii_case(prefix)
    {
        Some(&input[prefix_len..])
    } else {
        None
    }
}

pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);

        out.push(BASE64_TABLE[(b0 >> 2) as usize] as char);
        out.push(BASE64_TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64_TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_TABLE[(b2 & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if cleaned.is_empty() || cleaned.len() % 4 != 0 {
        return None;
    }

    let decode_val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };

    let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
    for chunk in cleaned.as_chunks::<4>().0 {
        let v0 = decode_val(chunk[0])?;
        let v1 = decode_val(chunk[1])?;
        out.push((v0 << 2) | (v1 >> 4));

        if chunk[2] != b'=' {
            let v2 = decode_val(chunk[2])?;
            out.push((v1 << 4) | (v2 >> 2));
            if chunk[3] != b'=' {
                let v3 = decode_val(chunk[3])?;
                out.push((v2 << 6) | v3);
            }
        } else if chunk[3] != b'=' {
            return None;
        }
    }
    Some(out)
}

pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn url_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = from_hex_digit(bytes[i + 1])?;
                let lo = from_hex_digit(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b'%' => return None,
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn from_hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn current_timestamp_items() -> Vec<SearchItem> {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs();
    let millis = dur.as_millis();
    let iso = format_utc_timestamp(secs as i64);

    vec![
        SearchItem::new(
            "dev:ts:secs",
            secs.to_string(),
            Action::CopyToClipboard(secs.to_string()),
        )
        .with_subtitle(format!("当前 Unix 秒级时间戳 · UTC {iso} · 回车复制"))
        .with_icon(IconSource::Builtin("calculator".into()))
        .with_score(2_200),
        SearchItem::new(
            "dev:ts:millis",
            millis.to_string(),
            Action::CopyToClipboard(millis.to_string()),
        )
        .with_subtitle("当前 Unix 毫秒级时间戳 · 回车复制")
        .with_icon(IconSource::Builtin("calculator".into()))
        .with_score(2_180),
        SearchItem::new("dev:ts:iso", iso.clone(), Action::CopyToClipboard(iso))
            .with_subtitle("当前 UTC ISO-8601 时间 · 回车复制")
            .with_icon(IconSource::Builtin("calculator".into()))
            .with_score(2_160),
    ]
}

fn parse_timestamp_item(raw: &str) -> Option<SearchItem> {
    let num: i64 = raw.parse().ok()?;
    let (secs, ms_part, unit) = if num.abs() >= 100_000_000_000 {
        (num.div_euclid(1_000), num.rem_euclid(1_000), "毫秒")
    } else {
        (num, 0, "秒")
    };
    let formatted = if ms_part > 0 {
        format!(
            "{}.{:03}Z",
            format_utc_timestamp(secs).trim_end_matches('Z'),
            ms_part
        )
    } else {
        format_utc_timestamp(secs)
    };

    Some(
        SearchItem::new(
            format!("dev:ts:parse:{raw}"),
            formatted.clone(),
            Action::CopyToClipboard(formatted),
        )
        .with_subtitle(format!("解析 {unit}级时间戳 {raw}（UTC）· 回车复制"))
        .with_icon(IconSource::Builtin("calculator".into()))
        .with_score(2_200),
    )
}

/// Howard Hinnant `civil_from_days` 算法：零外部依赖将 Unix 秒转为 UTC ISO-8601 字符串。
pub fn format_utc_timestamp(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400);

    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn number_conversion_items(val: u64) -> Vec<SearchItem> {
    let dec = val.to_string();
    let hex = format!("0x{val:X}");
    let bin = format!("0b{val:b}");

    vec![
        SearchItem::new(
            format!("dev:dec:{val}"),
            dec.clone(),
            Action::CopyToClipboard(dec),
        )
        .with_subtitle(format!("十进制 · {hex} · {bin} · 回车复制"))
        .with_icon(IconSource::Builtin("calculator".into()))
        .with_score(2_150),
        SearchItem::new(
            format!("dev:hex:{val}"),
            hex.clone(),
            Action::CopyToClipboard(hex),
        )
        .with_subtitle("十六进制 · 回车复制")
        .with_icon(IconSource::Builtin("calculator".into()))
        .with_score(2_120),
        SearchItem::new(
            format!("dev:bin:{val}"),
            bin.clone(),
            Action::CopyToClipboard(bin),
        )
        .with_subtitle("二进制 · 回车复制")
        .with_icon(IconSource::Builtin("calculator".into()))
        .with_score(2_100),
    ]
}

fn parse_hex_color(input: &str) -> Option<SearchItem> {
    let hex = input.strip_prefix('#')?;
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    let rgb_str = format!("rgb({r}, {g}, {b})");

    Some(
        SearchItem::new(
            format!("dev:color:{hex}"),
            rgb_str.clone(),
            Action::CopyToClipboard(rgb_str),
        )
        .with_subtitle(format!("颜色转换 {input} · 回车复制 RGB"))
        .with_icon(IconSource::Builtin("calculator".into()))
        .with_score(2_150),
    )
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn generate_uuid_v4() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = UUID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());

    let hi = splitmix64(nanos ^ (pid << 16) ^ seq);
    let lo = splitmix64(hi.wrapping_add(seq.wrapping_mul(0x517C_C1B7_2722_0A95)));

    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&hi.to_be_bytes());
    bytes[8..].copy_from_slice(&lo.to_be_bytes());

    // RFC 4122 version 4 & variant 10xx
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;

    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5],
        bytes[6], bytes[7],
        bytes[8], bytes[9],
        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_unix_epoch_and_known_timestamps() {
        assert_eq!(format_utc_timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc_timestamp(1_700_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn converts_hex_color_and_radix_and_uuid() {
        let provider = DevToolsProvider;

        let color = provider.dynamic_query("#4c78ff");
        assert_eq!(color.len(), 1);
        assert_eq!(color[0].title, "rgb(76, 120, 255)");

        let hex = provider.dynamic_query("0xff");
        assert_eq!(hex.first().map(|i| i.title.as_str()), Some("255"));

        let uuid = provider.dynamic_query("uuid");
        assert_eq!(uuid.len(), 1);
        assert_eq!(uuid[0].title.len(), 36);
        assert_eq!(&uuid[0].title[14..15], "4");
    }

    #[test]
    fn encodes_and_decodes_base64_and_url() {
        let encoded = base64_encode(b"Link Start!");
        assert_eq!(encoded, "TGluayBTdGFydCE=");
        assert_eq!(base64_decode(&encoded).as_deref(), Some(&b"Link Start!"[..]));

        let url_enc = url_encode("Link Start 中文");
        assert_eq!(url_decode(&url_enc).as_deref(), Some("Link Start 中文"));
    }
}
