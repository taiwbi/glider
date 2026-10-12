//! Pure conversion from TDLib text models to presentation blocks.

use std::collections::HashSet;
use std::sync::OnceLock;

use gtk::glib;
use regex::Regex;

use super::math;

#[derive(Clone, Debug)]
pub(super) enum Block {
    Text {
        markup: String,
        plain: String,
        kind: TextBlockKind,
    },
    RemoteImage {
        alt: String,
        url: String,
    },
    TelegramImage {
        document: tdlib::types::Document,
        width: i32,
        height: i32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TextBlockKind {
    #[default]
    Paragraph,
    Quote {
        id: usize,
        expandable: bool,
    },
    Code,
    Equation,
}

#[derive(Clone, Debug)]
struct EntityRange {
    id: usize,
    start: usize,
    end: usize,
    text: String,
    kind: tdlib::enums::TextEntityType,
}

#[derive(Clone, Debug)]
struct SpecialRange {
    start: usize,
    end: usize,
    kind: SpecialKind,
}

#[derive(Clone, Debug)]
enum SpecialKind {
    Equation(String),
    Image { alt: String, url: String },
}

pub(super) fn formatted_blocks(
    formatted: &tdlib::types::FormattedText,
    revealed_spoilers: &HashSet<usize>,
) -> Vec<Block> {
    if formatted.text.is_empty() {
        return Vec::new();
    }

    let entities = entity_ranges(&formatted.text, &formatted.entities);
    let specials = special_ranges(&formatted.text, &entities);
    let mut boundaries = vec![0, formatted.text.len()];

    for entity in &entities {
        boundaries.extend([entity.start, entity.end]);
    }
    for special in &specials {
        boundaries.extend([special.start, special.end]);
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut blocks = Vec::new();
    for range in boundaries.windows(2) {
        let start = range[0];
        let end = range[1];
        if start == end {
            continue;
        }

        if let Some(special) = specials
            .iter()
            .find(|special| special.start <= start && special.end >= end)
        {
            // A special occupies its whole range and will otherwise be emitted once
            // for every inline-entity boundary inside it.
            if start != special.start {
                continue;
            }
            match &special.kind {
                SpecialKind::Equation(source) => blocks.push(Block::Text {
                    markup: math::equation_markup(source),
                    plain: source.clone(),
                    kind: TextBlockKind::Equation,
                }),
                SpecialKind::Image { alt, url } => blocks.push(Block::RemoteImage {
                    alt: alt.clone(),
                    url: url.clone(),
                }),
            }
            continue;
        }

        let block_entity = entities.iter().find(|entity| {
            entity.start <= start
                && entity.end >= end
                && matches!(
                    entity.kind,
                    tdlib::enums::TextEntityType::BlockQuote
                        | tdlib::enums::TextEntityType::ExpandableBlockQuote
                        | tdlib::enums::TextEntityType::Pre
                        | tdlib::enums::TextEntityType::PreCode(_)
                )
        });

        let kind = match block_entity {
            Some(EntityRange {
                id,
                kind: tdlib::enums::TextEntityType::BlockQuote,
                ..
            }) => TextBlockKind::Quote {
                id: *id,
                expandable: false,
            },
            Some(EntityRange {
                id,
                kind: tdlib::enums::TextEntityType::ExpandableBlockQuote,
                ..
            }) => TextBlockKind::Quote {
                id: *id,
                expandable: true,
            },
            Some(EntityRange {
                kind: tdlib::enums::TextEntityType::PreCode(data),
                ..
            }) if is_math_language(&data.language) => TextBlockKind::Equation,
            Some(EntityRange {
                kind: tdlib::enums::TextEntityType::Pre | tdlib::enums::TextEntityType::PreCode(_),
                ..
            }) => TextBlockKind::Code,
            _ => TextBlockKind::Paragraph,
        };

        let raw = &formatted.text[start..end];
        let markup = if kind == TextBlockKind::Equation {
            math::equation_markup(raw)
        } else {
            inline_markup(raw, start, end, &entities, revealed_spoilers)
        };

        push_text_block(
            &mut blocks,
            Block::Text {
                markup,
                plain: raw.to_owned(),
                kind,
            },
        );
    }

    blocks
}

/// Converts TDLib's recursive instant-view rich text model. RichTextIcon is kept
/// as a real image block so callers can download it through the active session.
pub(super) fn telegram_blocks(text: &tdlib::enums::RichText) -> Vec<Block> {
    let mut tokens = Vec::new();
    flatten_telegram_text(text, &[], &mut tokens);

    let mut blocks = Vec::new();
    let mut markup = String::new();
    let mut plain = String::new();
    for token in tokens {
        match token {
            TelegramToken::Text {
                markup: token_markup,
                plain: token_plain,
            } => {
                markup.push_str(&token_markup);
                plain.push_str(&token_plain);
            }
            TelegramToken::Image {
                document,
                width,
                height,
            } => {
                if !markup.is_empty() {
                    blocks.push(Block::Text {
                        markup: std::mem::take(&mut markup),
                        plain: std::mem::take(&mut plain),
                        kind: TextBlockKind::Paragraph,
                    });
                }
                blocks.push(Block::TelegramImage {
                    document,
                    width,
                    height,
                });
            }
        }
    }
    if !markup.is_empty() {
        blocks.push(Block::Text {
            markup,
            plain,
            kind: TextBlockKind::Paragraph,
        });
    }
    blocks
}

fn push_text_block(blocks: &mut Vec<Block>, block: Block) {
    let Block::Text {
        markup,
        plain,
        kind,
    } = block
    else {
        blocks.push(block);
        return;
    };

    if let Some(Block::Text {
        markup: previous_markup,
        plain: previous_plain,
        kind: previous_kind,
    }) = blocks.last_mut()
    {
        if *previous_kind == kind {
            previous_markup.push_str(&markup);
            previous_plain.push_str(&plain);
            return;
        }
    }

    blocks.push(Block::Text {
        markup,
        plain,
        kind,
    });
}

fn entity_ranges(text: &str, entities: &[tdlib::types::TextEntity]) -> Vec<EntityRange> {
    let mut ranges = entities
        .iter()
        .enumerate()
        .filter_map(|(id, entity)| {
            let start = utf16_offset_to_byte(text, entity.offset.max(0) as usize)?;
            let end_units = entity.offset.max(0) as usize + entity.length.max(0) as usize;
            let end = utf16_offset_to_byte(text, end_units)?;
            (start < end).then(|| EntityRange {
                id,
                start,
                end,
                text: text[start..end].to_owned(),
                kind: entity.r#type.clone(),
            })
        })
        .collect::<Vec<_>>();
    ranges.sort_by_key(|entity| (entity.start, std::cmp::Reverse(entity.end)));
    ranges
}

fn utf16_offset_to_byte(text: &str, target: usize) -> Option<usize> {
    if target == 0 {
        return Some(0);
    }

    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if units == target {
            return Some(byte);
        }
        units += ch.len_utf16();
        if units > target {
            return None;
        }
    }
    (units == target).then_some(text.len())
}

fn inline_markup(
    raw: &str,
    start: usize,
    end: usize,
    entities: &[EntityRange],
    revealed_spoilers: &HashSet<usize>,
) -> String {
    let mut boundaries = vec![start, end];
    for entity in entities {
        if entity.start > start && entity.start < end {
            boundaries.push(entity.start);
        }
        if entity.end > start && entity.end < end {
            boundaries.push(entity.end);
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut output = String::new();
    for range in boundaries.windows(2) {
        let segment_start = range[0];
        let segment_end = range[1];
        let segment = &raw[segment_start - start..segment_end - start];
        let active = entities
            .iter()
            .filter(|entity| entity.start <= segment_start && entity.end >= segment_end)
            .collect::<Vec<_>>();

        let hidden_spoiler = active.iter().find(|entity| {
            matches!(entity.kind, tdlib::enums::TextEntityType::Spoiler)
                && !revealed_spoilers.contains(&entity.id)
        });

        let mut markup = if hidden_spoiler.is_some() {
            escape(&mask_spoiler(segment))
        } else if active.iter().any(|entity| {
            matches!(
                entity.kind,
                tdlib::enums::TextEntityType::Code
                    | tdlib::enums::TextEntityType::Pre
                    | tdlib::enums::TextEntityType::PreCode(_)
            )
        }) {
            escape(segment)
        } else {
            math::inline_markup(segment)
        };

        for entity in active.iter().rev() {
            use tdlib::enums::TextEntityType::*;
            markup = match &entity.kind {
                Bold => format!("<b>{markup}</b>"),
                Italic => format!("<i>{markup}</i>"),
                Underline => format!("<u>{markup}</u>"),
                Strikethrough => format!("<s>{markup}</s>"),
                Code => format!("<span font_family='monospace'>{markup}</span>"),
                Url => link(&crate::utils::linkify(&entity.text), markup),
                EmailAddress => link(&format!("mailto:{}", entity.text), markup),
                PhoneNumber => link(&format!("tel:{}", entity.text), markup),
                TextUrl(data) => link(&data.url, markup),
                Mention => link(
                    &format!(
                        "tg://resolve?domain={}",
                        entity.text.trim_start_matches('@')
                    ),
                    markup,
                ),
                MentionName(data) => link(&format!("tg://user?id={}", data.user_id), markup),
                Spoiler if hidden_spoiler.is_some_and(|spoiler| spoiler.id == entity.id) => link(
                    &format!("paper-plane-spoiler:{}", entity.id),
                    format!("<span underline='none' alpha='65%'>{markup}</span>"),
                ),
                MediaTimestamp(data) => link(
                    &format!("paper-plane-media-timestamp:{}", data.media_timestamp),
                    markup,
                ),
                BlockQuote | ExpandableBlockQuote | Pre | PreCode(_) | Spoiler | CustomEmoji(_)
                | Hashtag | Cashtag | BotCommand | BankCardNumber => markup,
            };
        }
        output.push_str(&markup);
    }
    output
}

fn special_ranges(text: &str, entities: &[EntityRange]) -> Vec<SpecialRange> {
    static IMAGE_RE: OnceLock<Regex> = OnceLock::new();
    static EQUATION_RE: OnceLock<Regex> = OnceLock::new();

    let image_re = IMAGE_RE.get_or_init(|| {
        Regex::new(r"(?m)^[\t ]*!\[([^\]\n]*)\]\((https?://[^)\s]+)\)[\t ]*(?:\n|$)").unwrap()
    });
    let equation_re = EQUATION_RE.get_or_init(|| {
        Regex::new(r"(?ms)^[\t ]*\$\$[\t ]*\n?(.*?)\n?[\t ]*\$\$[\t ]*(?:\n|$)").unwrap()
    });

    let mut ranges = Vec::new();
    for captures in image_re.captures_iter(text) {
        let whole = captures.get(0).unwrap();
        if overlaps_block_entity(whole.start(), whole.end(), entities) {
            continue;
        }
        ranges.push(SpecialRange {
            start: whole.start(),
            end: whole.end(),
            kind: SpecialKind::Image {
                alt: captures.get(1).unwrap().as_str().to_owned(),
                url: captures.get(2).unwrap().as_str().to_owned(),
            },
        });
    }
    for captures in equation_re.captures_iter(text) {
        let whole = captures.get(0).unwrap();
        if overlaps_block_entity(whole.start(), whole.end(), entities)
            || ranges
                .iter()
                .any(|range| range.start < whole.end() && range.end > whole.start())
        {
            continue;
        }
        ranges.push(SpecialRange {
            start: whole.start(),
            end: whole.end(),
            kind: SpecialKind::Equation(captures.get(1).unwrap().as_str().to_owned()),
        });
    }
    ranges.sort_by_key(|range| range.start);
    ranges
}

fn overlaps_block_entity(start: usize, end: usize, entities: &[EntityRange]) -> bool {
    entities.iter().any(|entity| {
        entity.start < end
            && entity.end > start
            && matches!(
                entity.kind,
                tdlib::enums::TextEntityType::BlockQuote
                    | tdlib::enums::TextEntityType::ExpandableBlockQuote
                    | tdlib::enums::TextEntityType::Pre
                    | tdlib::enums::TextEntityType::PreCode(_)
            )
    })
}

fn is_math_language(language: &str) -> bool {
    matches!(
        language.to_ascii_lowercase().as_str(),
        "math" | "latex" | "tex"
    )
}

fn mask_spoiler(text: &str) -> String {
    text.chars()
        .map(|ch| if ch == '\n' { '\n' } else { '█' })
        .collect()
}

fn link(uri: &str, contents: String) -> String {
    format!("<a href='{}'>{contents}</a>", escape(uri))
}

fn escape(text: &str) -> String {
    glib::markup_escape_text(text).into()
}

#[derive(Clone, Debug)]
enum TelegramStyle {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Fixed,
    Subscript,
    Superscript,
    Marked,
    Link(String),
}

#[derive(Clone, Debug)]
enum TelegramToken {
    Text {
        markup: String,
        plain: String,
    },
    Image {
        document: tdlib::types::Document,
        width: i32,
        height: i32,
    },
}

fn flatten_telegram_text(
    text: &tdlib::enums::RichText,
    styles: &[TelegramStyle],
    output: &mut Vec<TelegramToken>,
) {
    use tdlib::enums::RichText::*;

    match text {
        Plain(data) => {
            let mut markup = math::inline_markup(&data.text);
            for style in styles.iter().rev() {
                markup = match style {
                    TelegramStyle::Bold => format!("<b>{markup}</b>"),
                    TelegramStyle::Italic => format!("<i>{markup}</i>"),
                    TelegramStyle::Underline => format!("<u>{markup}</u>"),
                    TelegramStyle::Strikethrough => format!("<s>{markup}</s>"),
                    TelegramStyle::Fixed => {
                        format!("<span font_family='monospace'>{markup}</span>")
                    }
                    TelegramStyle::Subscript => {
                        format!("<span rise='-3500' size='smaller'>{markup}</span>")
                    }
                    TelegramStyle::Superscript => {
                        format!("<span rise='6500' size='smaller'>{markup}</span>")
                    }
                    TelegramStyle::Marked => {
                        format!("<span background='#f8e45c' foreground='#241f31'>{markup}</span>")
                    }
                    TelegramStyle::Link(uri) => link(uri, markup),
                };
            }
            output.push(TelegramToken::Text {
                markup,
                plain: data.text.clone(),
            });
        }
        Icon(data) => output.push(TelegramToken::Image {
            document: data.document.clone(),
            width: data.width,
            height: data.height,
        }),
        Anchor(_) => {}
        RichTexts(data) => {
            for child in &data.texts {
                flatten_telegram_text(child, styles, output);
            }
        }
        Bold(data) => with_style(&data.text, styles, TelegramStyle::Bold, output),
        Italic(data) => with_style(&data.text, styles, TelegramStyle::Italic, output),
        Underline(data) => with_style(&data.text, styles, TelegramStyle::Underline, output),
        Strikethrough(data) => with_style(&data.text, styles, TelegramStyle::Strikethrough, output),
        Fixed(data) => with_style(&data.text, styles, TelegramStyle::Fixed, output),
        Subscript(data) => with_style(&data.text, styles, TelegramStyle::Subscript, output),
        Superscript(data) => with_style(&data.text, styles, TelegramStyle::Superscript, output),
        Marked(data) => with_style(&data.text, styles, TelegramStyle::Marked, output),
        Url(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Link(data.url.clone()),
            output,
        ),
        EmailAddress(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Link(format!("mailto:{}", data.email_address)),
            output,
        ),
        PhoneNumber(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Link(format!("tel:{}", data.phone_number)),
            output,
        ),
        Reference(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Link(data.url.clone()),
            output,
        ),
        AnchorLink(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Link(data.url.clone()),
            output,
        ),
    }
}

fn with_style(
    text: &tdlib::enums::RichText,
    styles: &[TelegramStyle],
    style: TelegramStyle,
    output: &mut Vec<TelegramToken>,
) {
    let mut child_styles = styles.to_vec();
    child_styles.push(style);
    flatten_telegram_text(text, &child_styles, output);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_offsets_account_for_surrogate_pairs() {
        let text = "a😀b";
        assert_eq!(utf16_offset_to_byte(text, 1), Some(1));
        assert_eq!(utf16_offset_to_byte(text, 2), None);
        assert_eq!(utf16_offset_to_byte(text, 3), Some(5));
    }

    #[test]
    fn spoilers_are_hidden_and_revealable() {
        let formatted = tdlib::types::FormattedText {
            text: "secret words".into(),
            entities: vec![tdlib::types::TextEntity {
                offset: 0,
                length: 12,
                r#type: tdlib::enums::TextEntityType::Spoiler,
            }],
        };
        let hidden = formatted_blocks(&formatted, &HashSet::new());
        assert!(
            matches!(&hidden[0], Block::Text { markup, .. } if markup.contains("████████████"))
        );

        let revealed = formatted_blocks(&formatted, &HashSet::from([0]));
        assert!(
            matches!(&revealed[0], Block::Text { markup, .. } if markup.contains("secret words"))
        );
    }
}
