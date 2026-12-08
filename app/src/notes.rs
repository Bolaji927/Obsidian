//! Notes shown formatted in the work item panel: the Markdown split into blocks (headings,
//! paragraphs, lists, checklists, quotes, code, rules), each drawn by the panel with its own size,
//! and its text styled inline (bold, italic, strikethrough, code, links) by Slint's StyledText.

use slint::StyledText;

/// One block of formatted notes.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// "h1" … "h3", "p", "bullet", "number", "check", "quote", "code", "rule", "gap".
    pub kind: &'static str,
    /// The text, with its inline Markdown (plain text for code).
    pub text: String,
    /// Nesting of a list item, from 0.
    pub indent: i32,
    /// A checklist item's box.
    pub checked: bool,
    /// The number of an ordered item ("3."), or the bullet.
    pub marker: String,
    /// The line of the notes it starts on, from 0, for ticking a checklist box.
    pub line: i32,
}

fn block(kind: &'static str, text: impl Into<String>, line: usize) -> Block {
    Block { kind, text: text.into(), indent: 0, checked: false, marker: String::new(), line: line as i32 }
}

/// A list item's parts: indent, marker, rest.
fn list_item(line: &str) -> Option<(i32, String, &str)> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let spaces = line.len() - trimmed.len();
    let indent = (line[..spaces].chars().map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>() / 2) as i32;
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(bullet) {
            return Some((indent, "•".into(), rest));
        }
    }
    let digits = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < 10 {
        let after = &trimmed[digits..];
        if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
            return Some((indent, format!("{}.", &trimmed[..digits]), rest));
        }
    }
    None
}

/// Splits notes into blocks.
pub fn blocks(notes: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let lines: Vec<&str> = notes.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        // A fenced code block, up to its closing fence (or the end).
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence = &trimmed[..3];
            let start = i;
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim().starts_with(fence) {
                code.push(lines[i]);
                i += 1;
            }
            out.push(block("code", code.join("\n"), start));
            i += 1;
            continue;
        }
        if trimmed.is_empty() {
            if out.last().is_some_and(|b| b.kind != "gap") {
                out.push(block("gap", "", i));
            }
            i += 1;
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let kind = match hashes {
                1 => "h1",
                2 => "h2",
                _ => "h3",
            };
            out.push(block(kind, trimmed[hashes..].trim().trim_end_matches('#').trim_end(), i));
            i += 1;
            continue;
        }
        if trimmed.len() >= 3
            && ["-", "*", "_"].iter().any(|c| trimmed.chars().all(|x| x.to_string() == *c || x == ' '))
        {
            out.push(block("rule", "", i));
            i += 1;
            continue;
        }
        if let Some((indent, marker, rest)) = list_item(line) {
            let check = rest
                .strip_prefix("[ ] ")
                .map(|r| (false, r))
                .or_else(|| rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")).map(|r| (true, r)));
            let mut b = match check {
                Some((checked, text)) => Block { checked, ..block("check", text, i) },
                None if marker == "•" => block("bullet", rest, i),
                None => Block { marker: marker.clone(), ..block("number", rest, i) },
            };
            if b.kind == "bullet" {
                b.marker = marker;
            }
            b.indent = indent.min(4);
            out.push(b);
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('>') {
            let start = i;
            let mut quote = vec![rest.trim_start()];
            i += 1;
            while i < lines.len() && lines[i].trim().starts_with('>') {
                quote.push(lines[i].trim()[1..].trim_start());
                i += 1;
            }
            out.push(block("quote", quote.join("\n"), start));
            continue;
        }
        // A paragraph: lines up to a blank line or the start of another block. Line breaks stay,
        // as in Obsidian.
        let start = i;
        let mut text = vec![trimmed];
        i += 1;
        while i < lines.len() {
            let next = lines[i].trim();
            if next.is_empty()
                || next.starts_with('#')
                || next.starts_with('>')
                || next.starts_with("```")
                || list_item(lines[i]).is_some()
            {
                break;
            }
            text.push(next);
            i += 1;
        }
        out.push(block("p", text.join("\n"), start));
    }
    while out.last().is_some_and(|b| b.kind == "gap") {
        out.pop();
    }
    out
}

/// The styled text of a block: its inline Markdown, or plain text if Slint can't read it.
pub fn styled(block: &Block) -> StyledText {
    if block.kind == "code" || block.text.is_empty() {
        return StyledText::from_plain_text(&block.text);
    }
    // Headings are bold; a ticked item is struck through.
    let wrap = match block.kind {
        "h1" | "h2" | "h3" => "**",
        "check" if block.checked => "~~",
        _ => "",
    };
    // Each line is its own paragraph to Slint, which keeps the breaks; a line that would read as a
    // block of its own (a list or a heading) is escaped, since the block is already decided.
    let text: Vec<String> = block
        .text
        .lines()
        .map(|line| {
            let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
            let starts_block =
                line.starts_with(['#', '>', '-', '+', '=']) || (digits > 0 && line[digits..].starts_with(['.', ')']));
            let line = if starts_block { format!("\\{line}") } else { line.to_string() };
            if wrap.is_empty() || line.trim().is_empty() { line } else { format!("{wrap}{line}{wrap}") }
        })
        .collect();
    StyledText::from_markdown(&text.join("\n\n")).unwrap_or_else(|_| StyledText::from_plain_text(&block.text))
}

/// The notes with one checklist box ticked or cleared.
pub fn toggle_check(notes: &str, line: usize) -> Option<String> {
    let mut lines: Vec<String> = notes.lines().map(str::to_string).collect();
    let target = lines.get_mut(line)?;
    let (_, _, rest) = list_item(target)?;
    let at = target.len() - rest.len();
    let replacement = if rest.starts_with("[ ] ") {
        "[x] "
    } else if rest.starts_with("[x] ") || rest.starts_with("[X] ") {
        "[ ] "
    } else {
        return None;
    };
    target.replace_range(at..at + 4, replacement);
    let mut joined = lines.join("\n");
    if notes.ends_with('\n') {
        joined.push('\n');
    }
    Some(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_split_into_blocks() {
        let notes = "# Plan\n\nSome **bold** and *italic*,\nsecond line.\n\n- [ ] first\n  - [x] nested\n- plain\n1. one\n2) two\n\n> a quote\n> more\n\n---\n```rust\nlet x = 1;\n\nlet y = 2;\n```\nafter";
        let b = blocks(notes);
        let kinds: Vec<&str> = b.iter().map(|b| b.kind).collect();
        assert_eq!(
            kinds,
            [
                "h1", "gap", "p", "gap", "check", "check", "bullet", "number", "number", "gap", "quote", "gap", "rule",
                "code", "p"
            ]
        );
        assert_eq!(b[2].text, "Some **bold** and *italic*,\nsecond line.");
        assert_eq!((b[4].checked, b[4].line, b[5].checked, b[5].indent), (false, 5, true, 1));
        assert_eq!((b[7].marker.as_str(), b[8].marker.as_str()), ("1.", "2."));
        assert_eq!(b[10].text, "a quote\nmore");
        assert_eq!(b[13].text, "let x = 1;\n\nlet y = 2;");
        assert_eq!(b[14].text, "after");
    }

    #[test]
    fn a_box_ticks_and_clears() {
        let notes = "Todo\n- [ ] one\n  * [x] two\n";
        assert_eq!(toggle_check(notes, 1).as_deref(), Some("Todo\n- [x] one\n  * [x] two\n"));
        assert_eq!(toggle_check(notes, 2).as_deref(), Some("Todo\n- [ ] one\n  * [ ] two\n"));
        assert_eq!(toggle_check(notes, 0), None);
        assert_eq!(toggle_check(notes, 9), None);
    }

    #[test]
    fn styled_text_never_fails() {
        for text in [
            "**bold** and `code`",
            "<blink>odd</blink>",
            "1. not a list",
            "# not a heading",
            "[link](https://example.com)",
        ] {
            let _ = styled(&block("p", text, 0));
        }
        assert!(blocks("").is_empty());
        assert!(blocks("\n\n").is_empty());
    }
}
