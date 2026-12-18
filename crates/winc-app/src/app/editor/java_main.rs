//! 识别源文件中与文件名同名的顶层类型上的传统 Java 入口。这里只做轻量语法识别，
//! 不尝试解析符号或推断 Maven 模块；运行的命令总是用户显式绑定到该文件的项目配置。

mod lex;

use lex::{Token, identifier, tokens, translate};

/// 从尾部越过一个成对结构，返回左分隔符的位置。
fn open_before(prefix: &[Token<'_>], open: &str, close: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, token) in prefix.iter().enumerate().rev() {
        if token.text == close {
            depth += 1;
        } else if token.text == open {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// 识别尾部的 @Annotation 或 @pkg.Annotation(args)。
fn annotation_start(prefix: &[Token<'_>]) -> Option<usize> {
    let mut end = prefix.len();
    if prefix.last()?.text == ")" {
        end = open_before(prefix, "(", ")")?;
    }
    let mut i = end.checked_sub(1)?;
    if !identifier(prefix[i].text) {
        return None;
    }
    while i >= 2 && prefix[i - 1].text == "." && identifier(prefix[i - 2].text) {
        i -= 2;
    }
    let at = i.checked_sub(1)?;
    (prefix[at].text == "@").then_some(at)
}

fn main_modifiers(mut prefix: &[Token<'_>]) -> Option<bool> {
    let mut string_parameter = false;
    if prefix.last()?.text == ">" {
        let open = open_before(prefix, "<", ">")?;
        let mut angle = 0;
        let mut first = true;
        for token in &prefix[open + 1..prefix.len() - 1] {
            match token.text {
                "<" => angle += 1,
                ">" => angle -= 1,
                "," if angle == 0 => first = true,
                "String" if first && angle == 0 => string_parameter = true,
                _ => first = false,
            }
        }
        prefix = &prefix[..open];
    }
    let (mut public, mut static_) = (false, false);
    while let Some(last) = prefix.last() {
        if let Some(start) = annotation_start(prefix) {
            prefix = &prefix[..start];
            continue;
        }
        match last.text {
            "public" => public = true,
            "static" => static_ = true,
            "final" | "synchronized" | "strictfp" => {}
            _ => break,
        }
        prefix = &prefix[..prefix.len() - 1];
    }
    (public && static_).then_some(string_parameter)
}

/// 返回入参是否显式使用 java.lang.String；本文件中可见的同名类不能作为入口。
fn main_signature(declaration: &[Token<'_>]) -> Option<bool> {
    let mut it = declaration.iter().map(|t| t.text);
    if !matches!(
        (it.next(), it.next(), it.next()),
        (Some("void"), Some("main"), Some("("))
    ) {
        return None;
    }
    let mut ty = it.next();
    if ty == Some("final") {
        ty = it.next();
    }
    let qualified = ty == Some("java");
    if qualified {
        if !matches!(
            (it.next(), it.next(), it.next()),
            (Some("."), Some("lang"), Some("."))
        ) {
            return None;
        }
        ty = it.next();
    }
    if ty != Some("String") {
        return None;
    }
    let parameter = match it.next() {
        Some("[") if it.next() == Some("]") => it.next(),
        Some("...") => it.next(),
        Some(name) if identifier(name) && it.next() == Some("[") && it.next() == Some("]") => {
            Some(name)
        }
        _ => return None,
    };
    if !parameter.is_some_and(identifier) || it.next() != Some(")") {
        return None;
    }
    let body = match it.next() {
        Some("{") => true,
        Some("throws") => {
            it.find(|part| !identifier(part) && !matches!(*part, "." | ",")) == Some("{")
        }
        _ => false,
    };
    body.then_some(qualified)
}

pub(super) fn main_lines(source: &str, stem: &str) -> Vec<usize> {
    let Some((translated, starts)) = translate(source) else {
        return Vec::new();
    };
    let tokens = tokens(&translated, &starts);
    let mut lines = Vec::new();
    let (mut braces, mut parens) = (0usize, 0usize);
    let (mut next_owner, mut in_owner, mut shadows_string) = (false, false, false);
    for (i, token) in tokens.iter().enumerate() {
        if braces == 0 && parens == 0 && token.text == "import" {
            let path: Vec<_> = tokens[i + 1..]
                .iter()
                .map(|t| t.text)
                .take_while(|t| *t != ";")
                .collect();
            shadows_string |=
                path.last() == Some(&"String") && path != ["java", ".", "lang", ".", "String"];
        }

        let declares_type = parens == 0
            && matches!(token.text, "class" | "enum" | "record" | "interface")
            && i.checked_sub(1).is_none_or(|j| tokens[j].text != ".");
        if declares_type && (braces == 0 || (in_owner && braces == 1)) {
            let name = tokens.get(i + 1).map(|token| token.text);
            shadows_string |= name == Some("String");
            if braces == 0 {
                next_owner = name == Some(stem);
            }
        }
        if in_owner
            && braces == 1
            && parens == 0
            && token.text == "void"
            && let Some(qualified) = main_signature(&tokens[i..])
            && let Some(string_parameter) = main_modifiers(&tokens[..i])
            && (qualified || !string_parameter)
        {
            lines.push((tokens[i + 1].line, qualified));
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
    let mut lines: Vec<_> = lines
        .into_iter()
        .filter(|(_, qualified)| *qualified || !shadows_string)
        .map(|(line, _)| line)
        .collect();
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

    #[test]
    fn comments_and_newlines_map_to_unchanged_physical_lines() {
        let signature = "public static void main(String[] args) {}";
        for newline in ["\r", "\r\n", "\n"] {
            let source = ["class Main {", "// just a comment", signature, "}"].join(newline);
            assert_eq!(main_lines(&source, "Main"), [2], "{newline:?}");
        }
        for comment in [r"\u002f\u002f", r"\u002f\u002a"] {
            let source = format!("class Main {{\n{comment} {signature}\n}}");
            assert!(main_lines(&source, "Main").is_empty());
        }
        let source = format!("class Main {{\r// comment \\u000d \\u000a {signature}\r}}");
        assert_eq!(
            main_lines(&source, "Main"),
            [1],
            "escaped line breaks are not editor rows"
        );
        let source = r#"class Main { String literal = "\\u0022"; public static void ma\u0069n(String[] args) {} }"#;
        assert_eq!(main_lines(source, "Main"), [0]);
    }

    #[test]
    fn annotated_and_generic_methods_are_valid_entry_points() {
        for prefix in [
            "public @Deprecated static",
            "public static @Deprecated",
            "@api.Run(values = {1, 2}) public static <T extends Comparable<T>>",
        ] {
            let source =
                format!("class Main {{\n{prefix} void main(java.lang.String[] args) {{}}\n}}");
            assert_eq!(main_lines(&source, "Main"), [1], "{prefix}");
        }
    }

    #[test]
    fn obvious_string_shadowing_is_not_a_java_entry_point() {
        let local =
            "class Main { public static void main(String[] args) {} static class String {} }";
        assert!(main_lines(local, "Main").is_empty());
        assert_eq!(
            main_lines(
                &local.replace("main(String", "main(java.lang.String"),
                "Main"
            ),
            [0]
        );
        let imported =
            "import another.String; class Main { public static void main(String[] args) {} }";
        assert!(main_lines(imported, "Main").is_empty());
        let generic = "class Main { public static <String> void main(String[] args) {} }";
        assert!(main_lines(generic, "Main").is_empty());
    }
}
