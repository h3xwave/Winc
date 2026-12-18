//! 识别源文件中与文件名同名的顶层类型上的传统 Java 入口。这里只做轻量语法识别，
//! 不尝试解析符号或推断 Maven 模块；运行的命令总是用户显式绑定到该文件的项目配置。

#[derive(Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    line: usize,
}

fn ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$' | 128..=255)
}

fn ident_byte(byte: u8) -> bool {
    ident_start(byte) || byte.is_ascii_digit()
}

fn tokens(source: &str) -> Vec<Token<'_>> {
    let bytes = source.as_bytes();
    let (mut i, mut line) = (0, 0);
    let mut out = Vec::new();
    while i < bytes.len() {
        let start = i;
        let byte = bytes[i];
        let rest = &bytes[i..];
        if byte.is_ascii_whitespace() {
            line += usize::from(byte == b'\n');
            i += 1;
        } else if rest.starts_with(b"//") {
            i += rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
        } else if rest.starts_with(b"/*") {
            i = rest[2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map_or(bytes.len(), |n| i + n + 4);
            line += bytes[start..i].iter().filter(|&&b| b == b'\n').count();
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
            // 不能把字符串两侧的词拼成一个声明。
            out.push(Token {
                text: "<literal>",
                line,
            });
            line += bytes[start..i].iter().filter(|&&b| b == b'\n').count();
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

fn identifier(text: &str) -> bool {
    text.bytes().next().is_some_and(ident_start)
        && text.bytes().all(ident_byte)
        && !matches!(text, "null" | "true" | "false" | "_")
}

fn main_signature(declaration: &[Token<'_>]) -> bool {
    let mut it = declaration.iter().map(|t| t.text);
    if !matches!(
        (it.next(), it.next(), it.next()),
        (Some("void"), Some("main"), Some("("))
    ) {
        return false;
    }
    let mut ty = it.next();
    if ty == Some("final") {
        ty = it.next();
    }
    if ty == Some("java") {
        if !matches!(
            (it.next(), it.next(), it.next()),
            (Some("."), Some("lang"), Some("."))
        ) {
            return false;
        }
        ty = it.next();
    }
    if ty != Some("String") {
        return false;
    }
    let parameter = match it.next() {
        Some("[") if it.next() == Some("]") => it.next(),
        Some("...") => it.next(),
        // Java 还允许把数组的方括号放在参数名后面。
        Some(name) if identifier(name) && it.next() == Some("[") && it.next() == Some("]") => {
            Some(name)
        }
        _ => return false,
    };
    if !parameter.is_some_and(identifier) || it.next() != Some(")") {
        return false;
    }
    match it.next() {
        Some("{") => true,
        Some("throws") => {
            it.find(|part| !identifier(part) && !matches!(*part, "." | ",")) == Some("{")
        }
        _ => false,
    }
}

pub(super) fn main_lines(source: &str, stem: &str) -> Vec<usize> {
    let tokens = tokens(source);
    let mut lines = Vec::new();
    let (mut braces, mut parens) = (0usize, 0usize);
    let (mut next_owner, mut in_owner) = (false, false);
    for (i, token) in tokens.iter().enumerate() {
        if braces == 0
            && parens == 0
            && matches!(token.text, "class" | "enum" | "record" | "interface")
            && i.checked_sub(1).is_none_or(|j| tokens[j].text != ".")
        {
            next_owner = tokens.get(i + 1).is_some_and(|t| t.text == stem);
        }
        if in_owner && braces == 1 && parens == 0 && token.text == "void" {
            let modifiers = tokens[..i].iter().rev().map(|t| t.text).take_while(|t| {
                matches!(
                    *t,
                    "public" | "static" | "final" | "synchronized" | "strictfp"
                )
            });
            let (mut public, mut static_) = (false, false);
            for modifier in modifiers {
                public |= modifier == "public";
                static_ |= modifier == "static";
            }
            if public && static_ && main_signature(&tokens[i..]) {
                lines.push(tokens[i + 1].line);
            }
        }
        match token.text {
            "(" => parens += 1,
            ")" => parens = parens.saturating_sub(1),
            "{" => {
                if braces == 0 && parens == 0 {
                    in_owner = next_owner;
                    next_owner = false;
                }
                braces += 1;
            }
            "}" => {
                braces = braces.saturating_sub(1);
                if braces == 0 {
                    in_owner = false;
                }
            }
            _ => {}
        }
    }
    lines.dedup();
    lines
}

#[cfg(test)]
mod tests {
    use super::main_lines;

    #[test]
    fn recognizes_conventional_java_main_declarations() {
        for signature in [
            "public static void main(String[] args)",
            "public static void main(String args[])",
            "static public final void main(java.lang.String... args) throws java.io.IOException",
            "public static void\n main(final String [] 输入)",
        ] {
            let source = format!("class Main {{\n {signature} {{}}\n}}");
            assert_eq!(
                main_lines(&source, "Main"),
                [source[..source.find("main(").unwrap()]
                    .matches('\n')
                    .count()]
            );
        }
    }

    #[test]
    fn ignores_comments_literals_calls_overloads_and_abstract_declarations() {
        let source = r#"
class Main {
    // public static void main(String[] a) {}
    /* public static void main(String[] a) {} */
    String str = "public static void main(String[] a) {}";
    String text = """
        public static void main(String[] a) {}
        """;
    char quote = '"';
    void f() { Main.main(new String[0]); }
    private static void main(String[] a) {}
    public void main(String[] a) {}
    public static void main(int[] a) {}
    public static void main(String[] a, int extra) {}
    public static void main(String[] a);
}
"#;
        assert!(main_lines(source, "Main").is_empty());
    }

    #[test]
    fn ignores_nested_or_other_types_in_the_same_file() {
        assert!(
            main_lines(
                "class Other { public static void main(String[] a) {} }
             class Main { static class Nested { public static void main(String[] a) {} } }",
                "Main",
            )
            .is_empty()
        );
    }
}
