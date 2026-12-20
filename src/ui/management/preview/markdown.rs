use super::*;
use gpui::{HighlightStyle, StyledText};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::ops::Range;

#[derive(Default, PartialEq)]
enum Kind {
    #[default]
    Text,
    Heading(HeadingLevel),
    Metadata,
    Code,
    Rule,
}

#[derive(Default)]
pub(super) struct Block {
    kind: Kind,
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
}

impl Block {
    fn flush(&mut self, blocks: &mut Vec<Self>) {
        let mut block = std::mem::take(self);
        if block.text.ends_with('\n') {
            block.text.pop();
        }
        if !block.text.is_empty() || block.kind == Kind::Rule {
            blocks.push(block);
        }
    }

    fn push(&mut self, text: &str, bold: bool, code: bool) {
        let start = self.text.len();
        self.text.push_str(text);
        if (bold || code) && !text.is_empty() {
            self.highlights.push((
                start..self.text.len(),
                HighlightStyle {
                    font_weight: bold.then_some(FontWeight::BOLD),
                    color: code.then(|| rgb(TEAL).into()),
                    background_color: code.then(|| rgb(0xe6f5f1).into()),
                    ..Default::default()
                },
            ));
        }
    }

    pub(super) fn element(&self) -> Div {
        let mut body = div()
            .text_color(rgb(INK))
            .text_size(px(14.))
            .line_height(px(24.));
        body = match self.kind {
            Kind::Heading(level) => {
                let size = match level {
                    HeadingLevel::H1 => 23.,
                    HeadingLevel::H2 => 19.,
                    _ => 16.,
                };
                body.pt_2()
                    .text_size(px(size))
                    .line_height(px(size * 1.5))
                    .font_weight(FontWeight::BOLD)
            }
            Kind::Metadata => body
                .rounded_lg()
                .p_3()
                .bg(rgb(0xeaf6f3))
                .text_color(rgb(0x215950))
                .text_size(px(13.))
                .line_height(px(21.)),
            Kind::Code => monospace(body).p_3().rounded_lg().bg(rgb(BG)),
            Kind::Rule => return div().h(px(1.)).bg(rgb(LINE)),
            Kind::Text => body,
        };
        body.child(
            StyledText::new(self.text.clone()).with_highlights(self.highlights.iter().cloned()),
        )
    }
}

// Only create native text. Links, images and embedded HTML never trigger I/O.
pub(super) fn parse(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut block = Block::default();
    let mut lists = Vec::new();
    let mut strong = 0;
    let options = Options::ENABLE_YAML_STYLE_METADATA_BLOCKS | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => block.kind = Kind::Heading(level),
            Event::Start(Tag::MetadataBlock(_)) => block.kind = Kind::Metadata,
            Event::Start(Tag::CodeBlock(_)) => block.kind = Kind::Code,
            Event::Start(Tag::Strong) => strong += 1,
            Event::End(TagEnd::Strong) => strong -= 1,
            Event::Start(Tag::List(first)) => {
                block.flush(&mut blocks);
                lists.push(first);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                block
                    .text
                    .push_str(&"    ".repeat(lists.len().saturating_sub(1).min(8)));
                if let Some(Some(n)) = lists.last_mut() {
                    block.text.push_str(&format!("{n}. "));
                    *n += 1;
                } else {
                    block.text.push_str("•  ");
                }
            }
            Event::TaskListMarker(checked) => {
                block.text.push_str(if checked { "☑ " } else { "☐ " })
            }
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => {
                block.push(&t, strong > 0, false)
            }
            Event::Code(t) => block.push(&t, strong > 0, true),
            Event::SoftBreak | Event::HardBreak => block.text.push('\n'),
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::HtmlBlock
                | TagEnd::MetadataBlock(_),
            ) => block.flush(&mut blocks),
            Event::Rule => {
                block.kind = Kind::Rule;
                block.flush(&mut blocks);
            }
            _ => {}
        }
    }
    block.flush(&mut blocks);
    blocks
}

#[test]
fn preview_preserves_skill_metadata_lists_code_and_inline_ranges() {
    let blocks = parse(
        "---\nname: review\n---\n# 確認\n\n1. **日本語**\n2. Next\n\n~~~rust\nlet a = 1;\n~~~\n\n![図](https://example.com/figure.png)",
    );
    assert!(blocks[0].kind == Kind::Metadata);
    assert_eq!(blocks[0].text, "name: review");
    assert!(blocks[1].kind == Kind::Heading(HeadingLevel::H1));
    assert_eq!(&blocks[2].text[blocks[2].highlights[0].0.clone()], "日本語");
    assert_eq!(blocks[3].text, "2. Next");
    assert!(blocks[4].kind == Kind::Code);
    assert_eq!(blocks[4].text, "let a = 1;");
    assert_eq!(blocks[5].text, "図");
}
