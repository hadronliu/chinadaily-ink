//! 极简容错 HTML 扫描器（零第三方依赖）。只做一件事：按文档顺序取出全部 `<a>` 的
//! 链接、归一化文本和祖先元素的 class 链，供上层按容器 class 定位首页头条区。
//! 不构建完整 DOM，也不做 HTML5 树构建那样的纠错：未闭合标签按「结束标签弹栈到
//! 同名元素，找不到就忽略」处理，足以应对新闻首页这类服务端渲染的规整页面。

/// 一个 `<a>` 元素。`ancestors` 由外到内列出打开中的 (标签名小写, class 属性原值)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Anchor {
    pub href: String,
    pub text: String,
    pub ancestors: Vec<(String, String)>,
}

/// 没有结束标签的元素：入栈会让之后的结束标签全部错位。
const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];
/// 正文原样延续到对应结束标签，其中的 `<`、`&` 都不是标记。
const RAW_TEXT_ELEMENTS: &[&str] = &["script", "style"];
/// 实体名最长 10 个字符（不含 `&` 和 `;`），更长的当作普通文本。
const MAX_ENTITY_LEN: usize = 10;

pub(crate) fn anchors(html: &str) -> Vec<Anchor> {
    let mut out = Vec::new();
    let mut stack: Vec<(String, String)> = Vec::new();
    let mut current: Option<Anchor> = None;
    let mut i = 0;
    while let Some(offset) = html[i..].find('<') {
        let markup = i + offset;
        if let Some(a) = current.as_mut() {
            a.text.push_str(&html[i..markup]);
        }
        i = markup;
        let Some(tag) = Tag::parse(&html[i..]) else {
            // 孤立的 "<"（如正文里的 "a < b"）是普通字符。
            if let Some(a) = current.as_mut() {
                a.text.push('<');
            }
            i += 1;
            continue;
        };
        i += tag.len;
        match tag.kind {
            TagKind::Bypass => {}
            TagKind::End(name) => {
                if name == "a" {
                    if let Some(a) = current.take() {
                        out.push(a.with_normalized_text());
                    }
                }
                if let Some(pos) = stack.iter().rposition(|(t, _)| *t == name) {
                    stack.truncate(pos);
                }
            }
            TagKind::Start { name, attrs, self_closing } => {
                if name == "a" {
                    // HTML 不允许 <a> 嵌套，浏览器遇到新 <a> 会先闭合前一个；这里照做。
                    if let Some(a) = current.take() {
                        out.push(a.with_normalized_text());
                    }
                    current = Some(Anchor {
                        href: attr(&attrs, "href"),
                        text: String::new(),
                        ancestors: stack.clone(),
                    });
                }
                if !self_closing && !VOID_ELEMENTS.contains(&name.as_str()) {
                    stack.push((name.clone(), attr(&attrs, "class")));
                }
                if !self_closing && RAW_TEXT_ELEMENTS.contains(&name.as_str()) {
                    i += find_end_tag(&html[i..], &name).unwrap_or(html.len() - i);
                }
            }
        }
    }
    if let Some(a) = current.as_mut() {
        a.text.push_str(&html[i..]);
    }
    // 文档在 <a> 闭合前结束：已取到的文本仍然有效。
    if let Some(a) = current.take() {
        out.push(a.with_normalized_text());
    }
    out
}

impl Anchor {
    fn with_normalized_text(mut self) -> Self {
        self.text = normalize_text(&self.text);
        self
    }
}

enum TagKind {
    Start { name: String, attrs: Vec<(String, String)>, self_closing: bool },
    End(String),
    /// 注释 / doctype / 处理指令：整体跳过。
    Bypass,
}

struct Tag {
    kind: TagKind,
    /// 占用的字节数（从 `<` 算起）。
    len: usize,
}

impl Tag {
    /// 解析 `src` 开头的一个标记；`src` 以 `<` 起始，不是标记时返回 None。
    fn parse(src: &str) -> Option<Tag> {
        let b = src.as_bytes();
        let bypass = |end: Option<usize>| Some(Tag { kind: TagKind::Bypass, len: end.unwrap_or(b.len()) });
        if let Some(body) = src.strip_prefix("<!--") {
            return bypass(body.find("-->").map(|p| p + 4 + 3));
        }
        if src.starts_with("<!") || src.starts_with("<?") {
            return bypass(src.find('>').map(|p| p + 1));
        }
        let mut i = 1;
        let closing = b.get(i) == Some(&b'/');
        if closing {
            i += 1;
        }
        // 标签名首字符必须是字母：`1<2` 里的 "<2" 不是标记。
        if !b.get(i).is_some_and(u8::is_ascii_alphabetic) {
            return None;
        }
        let name_start = i;
        i += 1;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-') {
            i += 1;
        }
        let name = src[name_start..i].to_ascii_lowercase();
        if closing {
            let end = src[i..].find('>')? + i;
            return Some(Tag { kind: TagKind::End(name), len: end + 1 });
        }
        let mut attrs = Vec::new();
        let mut self_closing = false;
        while i < b.len() {
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            match b.get(i) {
                Some(b'>') => {
                    i += 1;
                    break;
                }
                Some(b'/') if b.get(i + 1) == Some(&b'>') => {
                    self_closing = true;
                    i += 2;
                    break;
                }
                _ => {}
            }
            let start = i;
            while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>') {
                i += 1;
            }
            let key = src[start..i].to_ascii_lowercase();
            let mut value = String::new();
            if b.get(i) == Some(&b'=') {
                i += 1;
                while i < b.len() && b[i].is_ascii_whitespace() {
                    i += 1;
                }
                if matches!(b.get(i), Some(b'"' | b'\'')) {
                    let quote = b[i];
                    i += 1;
                    let value_start = i;
                    while i < b.len() && b[i] != quote {
                        i += 1;
                    }
                    value = src[value_start..i].to_string();
                    i += usize::from(i < b.len());
                } else {
                    let value_start = i;
                    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                        i += 1;
                    }
                    value = src[value_start..i].to_string();
                }
            }
            if !key.is_empty() {
                attrs.push((key, value));
            }
        }
        Some(Tag { kind: TagKind::Start { name, attrs, self_closing }, len: i })
    }
}

fn attr(attrs: &[(String, String)], name: &str) -> String {
    attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()).unwrap_or_default()
}

/// 查找 `src` 中名为 `name` 的结束标签（返回 `<` 的位置），大小写不敏感。
fn find_end_tag(src: &str, name: &str) -> Option<usize> {
    // 只做 ASCII 小写化，字节偏移与原串保持一致。
    let lower = src.to_ascii_lowercase();
    let needle = format!("</{name}");
    lower.match_indices(&needle).find_map(|(p, _)| {
        let after = &lower[p + needle.len()..];
        (after.is_empty() || after.starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/'))
            .then_some(p)
    })
}

/// 文本归一化：解码常见实体、各种空白折叠为单个空格、去掉首尾空白。
fn normalize_text(raw: &str) -> String {
    let decoded = decode_entities(raw);
    let mut out = String::with_capacity(decoded.len());
    let mut pending_space = false;
    for ch in decoded.chars() {
        if ch.is_whitespace() || ch == '\u{FEFF}' {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let semicolon = rest[1..].find(';').filter(|&end| end <= MAX_ENTITY_LEN);
        match semicolon.and_then(|end| decode_entity(&rest[1..1 + end])) {
            Some(ch) => {
                out.push(ch);
                rest = &rest[semicolon.unwrap_or(0) + 2..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 只认首页常见实体；不认识的保留原文。
fn decode_entity(name: &str) -> Option<char> {
    if let Some(numeric) = name.strip_prefix('#') {
        let code = match numeric.strip_prefix('x').or_else(|| numeric.strip_prefix('X')) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => numeric.parse().ok()?,
        };
        return char::from_u32(code);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{A0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "middot" => '·',
        "times" => '×',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(a: &Anchor) -> Vec<&str> {
        a.ancestors.iter().map(|(_, c)| c.as_str()).collect()
    }

    #[test]
    fn collects_anchors_in_document_order_with_ancestor_classes() {
        let html = r#"
            <div class="Home_Focus_Swiper swiper-container"><div class="swiper-slide">
              <h4><a href="//www.chinadaily.com.cn/a/202612/17/WS1.html">First &amp; foremost</a></h4>
            </div></div>
            <ul class="Home_Focus_List"><li><a href='/a/202612/16/WS2.html'>Second</a></li></ul>
        "#;
        let found = anchors(html);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].href, "//www.chinadaily.com.cn/a/202612/17/WS1.html");
        assert_eq!(found[0].text, "First & foremost");
        // 祖先链由外到内，含没有 class 的 <h4>。
        assert_eq!(classes(&found[0]), ["Home_Focus_Swiper swiper-container", "swiper-slide", ""]);
        assert_eq!(found[1].text, "Second");
        assert_eq!(classes(&found[1]), ["Home_Focus_List", ""]);
    }

    #[test]
    fn skips_comments_scripts_and_style_bodies() {
        let html = r#"
            <!-- <a href="/a/202601/01/OLD.html">commented out</a> -->
            <script>if (1 < 2) { document.write("<a href='/a/202601/01/JS.html'>js</a>"); }</script>
            <style>a[href]::after { content: "</a>"; }</style>
            <a href="/a/202601/01/OK.html">real</a>
        "#;
        let found = anchors(html);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text, "real");
    }

    #[test]
    fn tolerates_unclosed_and_stray_tags() {
        // <p>、<li> 未闭合，外加一个多余的 </span>：都不能让 class 祖先链错位。
        let html = r#"
            <div class="Home_Focus_List"><ul>
              <li><p><a href="/a/202601/01/WS1.html"><img src="x.png"></a>
              <h4><a href="/a/202601/01/WS1.html">One</a></h4></span>
              <li><a href="/a/202601/01/WS2.html">Two</a>
            </ul></div>
            <a href="/a/202601/01/WS3.html">Outside</a>
        "#;
        let found = anchors(html);
        let texts: Vec<&str> = found.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(texts, ["", "One", "Two", "Outside"]);
        assert!(classes(&found[1]).contains(&"Home_Focus_List"));
        assert!(classes(&found[3]).is_empty());
    }

    #[test]
    fn nested_anchor_closes_the_previous_one() {
        let html = r#"<div class="wrap"><a href="/a/202601/01/A.html">outer<a href="/a/202601/01/B.html">inner</a></div>"#;
        let found = anchors(html);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].text.as_str(), found[1].text.as_str()), ("outer", "inner"));
        // 内层 <a> 的祖先链是 div.wrap 加上那个仍未闭合的外层 <a>。
        assert_eq!(classes(&found[1]), ["wrap", ""]);
    }

    #[test]
    fn keeps_text_of_anchor_unclosed_at_end_of_document() {
        let found = anchors(r#"<a href="/a/202601/01/A.html">trailing text"#);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text, "trailing text");
    }

    #[test]
    fn handles_attribute_quoting_variants() {
        let html = r##"<A HREF="/a/202601/01/A.html" data-x="a > b" class=Lone target=_blank>Up</A>"##;
        let found = anchors(html);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].href, "/a/202601/01/A.html");
        assert_eq!(found[0].text, "Up");
    }

    #[test]
    fn literal_angle_bracket_in_text_is_kept() {
        let found = anchors(r#"<a href="/a/202601/01/A.html">a < b and 1<2</a>"#);
        assert_eq!(found[0].text, "a < b and 1<2");
    }

    #[test]
    fn decodes_entities_and_collapses_whitespace() {
        let html = "<a href=\"/a/202601/01/A.html\">\n  Xi&#39;s &quot;plan&quot;\n   &mdash; ok &#x41;&#66;&amp;unknown; &too long entity; &nbsp;end\n</a>";
        let found = anchors(html);
        assert_eq!(
            found[0].text,
            "Xi's \"plan\" — ok AB&unknown; &too long entity; end"
        );
    }
}
