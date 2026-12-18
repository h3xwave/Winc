//! Java Unicode 转义先于注释和字符串等词法处理（JLS 3.3）；序号仍取编辑器物理行。

use std::borrow::Cow;

#[derive(Clone, Copy)]
pub(super) struct Token<'a> {
    pub text: &'a str,
    pub line: usize,
}

fn line_end(byte: u8) -> bool {
    matches!(byte, b'\r' | b'\n')
}

fn raw_break(bytes: &[u8]) -> usize {
    if bytes.starts_with(b"\r\n") {
        2
    } else {
        usize::from(bytes.first().is_some_and(|&b| line_end(b)))
    }
}

fn escaped(bytes: &[u8]) -> Option<(u32, usize)> {
    let digits = bytes.iter().skip(1).take_while(|&&b| b == b'u').count() + 1;
    let end = digits + 4;
    let hex = std::str::from_utf8(bytes.get(digits..end)?).ok()?;
    hex.bytes().all(|b| b.is_ascii_hexdigit()).then_some(())?;
    Some((u32::from_str_radix(hex, 16).ok()?, end))
}

/// 翻译后文本与每个物理行起点在其中的字节偏移。由转义产生的 CR/LF 不写入行表。
pub(super) fn translate(source: &str) -> Option<(Cow<'_, str>, Vec<usize>)> {
    let mut starts = vec![0];
    let mut rest = source;
    if !source.contains(r"\u") {
        for (i, byte) in source.bytes().enumerate() {
            let next = source.as_bytes().get(i + 1);
            if byte == b'\n' || (byte == b'\r' && next != Some(&b'\n')) {
                starts.push(i + 1);
            }
        }
        return Some((Cow::Borrowed(source), starts));
    }

    let mut code = String::with_capacity(source.len());
    let mut slashes = 0usize;
    let mut prev_escape = false;
    while !rest.is_empty() {
        let bytes = rest.as_bytes();
        let eligible = prev_escape || slashes.is_multiple_of(2);
        let physical_break = raw_break(bytes);
        let ch;
        if eligible && rest.starts_with(r"\u") {
            let (mut unit, mut used) = escaped(bytes)?;
            if (0xD800..=0xDBFF).contains(&unit)
                && bytes.get(used..)?.starts_with(b"\\u")
                && let Some((low, n)) = escaped(&bytes[used..])
                && (0xDC00..=0xDFFF).contains(&low)
            {
                unit = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                used += n;
            }
            ch = char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER);
            rest = &rest[used..];
            code.push(ch);
            prev_escape = true;
        } else if physical_break > 0 {
            code.push_str(&rest[..physical_break]);
            starts.push(code.len());
            rest = &rest[physical_break..];
            prev_escape = false;
            slashes = 0;
            continue;
        } else {
            ch = rest.chars().next()?;
            code.push(ch);
            rest = &rest[ch.len_utf8()..];
            prev_escape = false;
        }
        slashes = if ch == '\\' { slashes + 1 } else { 0 };
    }
    Some((Cow::Owned(code), starts))
}

fn ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$' | 128..=255)
}

fn ident_byte(byte: u8) -> bool {
    ident_start(byte) || byte.is_ascii_digit()
}

pub(super) fn identifier(text: &str) -> bool {
    text.bytes().next().is_some_and(ident_start)
        && text.bytes().all(ident_byte)
        && !matches!(text, "null" | "true" | "false" | "_")
}

pub(super) fn tokens<'a>(source: &'a str, starts: &[usize]) -> Vec<Token<'a>> {
    let bytes = source.as_bytes();
    let (mut i, mut line) = (0, 0);
    let mut out = Vec::new();
    while i < bytes.len() {
        let start = i;
        let byte = bytes[i];
        let rest = &bytes[i..];
        while starts.get(line + 1).is_some_and(|&pos| pos <= start) {
            line += 1;
        }
        if byte.is_ascii_whitespace() {
            i += 1;
        } else if rest.starts_with(b"//") {
            i += rest
                .iter()
                .copied()
                .position(line_end)
                .unwrap_or(rest.len());
        } else if rest.starts_with(b"/*") {
            i = rest[2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map_or(bytes.len(), |n| i + n + 4);
        } else if matches!(byte, b'\'' | b'"') {
            let quotes: &[u8] = if rest.starts_with(b"\"\"\"") {
                b"\"\"\""
            } else {
                &bytes[i..i + 1]
            };
            i += quotes.len();
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i..].starts_with(quotes) {
                    i += quotes.len();
                    break;
                } else {
                    i += 1;
                }
            }
            out.push(Token {
                text: "<literal>",
                line,
            });
        } else {
            i += if rest.starts_with(b"...") { 3 } else { 1 };
            if ident_byte(byte) {
                while bytes.get(i).is_some_and(|&b| ident_byte(b)) {
                    i += 1;
                }
            }
            out.push(Token {
                text: &source[start..i],
                line,
            });
        }
    }
    out
}
