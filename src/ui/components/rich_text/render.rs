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

pub(super) enum RichSegment {
    Text {
        markup: String,
        plain: String,
    },
    Button {
        label: String,
        style: tdlib::enums::ButtonStyle,
        action: tdlib::enums::InlineKeyboardButtonType,
    },
    Image {
        document: tdlib::types::Document,
        width: i32,
        height: i32,
    },
}

pub(super) fn contains_inline_button(text: &tdlib::enums::RichText) -> bool {
    use tdlib::enums::RichText::*;

    match text {
        Button(_) => true,
        RichTexts(data) => data.texts.iter().any(contains_inline_button),
        Bold(data) => contains_inline_button(&data.text),
        Italic(data) => contains_inline_button(&data.text),
        Underline(data) => contains_inline_button(&data.text),
        Strikethrough(data) => contains_inline_button(&data.text),
        Spoiler(data) => contains_inline_button(&data.text),
        Subscript(data) => contains_inline_button(&data.text),
        Superscript(data) => contains_inline_button(&data.text),
        Marked(data) => contains_inline_button(&data.text),
        DateTime(data) => contains_inline_button(&data.text),
        Mention(data) => contains_inline_button(&data.text),
        Hashtag(data) => contains_inline_button(&data.text),
        Cashtag(data) => contains_inline_button(&data.text),
        BankCardNumber(data) => contains_inline_button(&data.text),
        TonAddress(data) => contains_inline_button(&data.text),
        BotCommand(data) => contains_inline_button(&data.text),
        Fixed(data) => contains_inline_button(&data.text),
        MentionName(data) => contains_inline_button(&data.text),
        Url(data) => contains_inline_button(&data.text),
        EmailAddress(data) => contains_inline_button(&data.text),
        PhoneNumber(data) => contains_inline_button(&data.text),
        Reference(data) => contains_inline_button(&data.text),
        ReferenceLink(data) => contains_inline_button(&data.text),
        AnchorLink(data) => contains_inline_button(&data.text),
        Diff(data) => contains_inline_button(&data.text) || contains_inline_button(&data.old_text),
        Plain(_) | CustomEmoji(_) | MathematicalExpression(_) | Icon(_) | Anchor(_) => false,
    }
}

/// Converts TDLib's recursive rich-text model (`RichText`). `RichText::Icon`
/// is kept as a real image block so callers can download it through the active
/// session. `next_spoiler_id` lets multiple rich-text runs in the same view
/// keep independent spoiler reveal states.
pub(super) fn telegram_blocks(
    text: &tdlib::enums::RichText,
    revealed_spoilers: &HashSet<usize>,
    next_spoiler_id: &mut usize,
    copy_texts: &mut Vec<String>,
) -> Vec<Block> {
    let mut ctx = FlattenCtx {
        revealed_spoilers,
        next_spoiler_id,
        copy_texts,
        emit_button_segments: false,
    };
    let mut tokens = Vec::new();
    flatten_telegram_text(text, &[], &mut ctx, &mut tokens);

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
            TelegramToken::Button { label, .. } => {
                markup.push_str(&escape(&label));
                plain.push_str(&label);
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

pub(super) fn telegram_segments(
    text: &tdlib::enums::RichText,
    revealed_spoilers: &HashSet<usize>,
    next_spoiler_id: &mut usize,
    copy_texts: &mut Vec<String>,
) -> Vec<RichSegment> {
    let mut ctx = FlattenCtx {
        revealed_spoilers,
        next_spoiler_id,
        copy_texts,
        emit_button_segments: true,
    };
    let mut tokens = Vec::new();
    flatten_telegram_text(text, &[], &mut ctx, &mut tokens);

    let mut segments = Vec::new();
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
            TelegramToken::Button {
                label,
                style,
                action,
            } => {
                if !markup.is_empty() {
                    segments.push(RichSegment::Text {
                        markup: std::mem::take(&mut markup),
                        plain: std::mem::take(&mut plain),
                    });
                }
                segments.push(RichSegment::Button {
                    label,
                    style,
                    action,
                });
            }
            TelegramToken::Image {
                document,
                width,
                height,
            } => {
                if !markup.is_empty() {
                    segments.push(RichSegment::Text {
                        markup: std::mem::take(&mut markup),
                        plain: std::mem::take(&mut plain),
                    });
                }
                segments.push(RichSegment::Image {
                    document,
                    width,
                    height,
                });
            }
        }
    }
    if !markup.is_empty() {
        segments.push(RichSegment::Text { markup, plain });
    }
    segments
}

pub(super) fn rich_text_plain(text: &tdlib::enums::RichText) -> String {
    let mut output = String::new();
    append_rich_text_plain(text, &mut output);
    output
}

fn append_rich_text_plain(text: &tdlib::enums::RichText, output: &mut String) {
    use tdlib::enums::RichText::*;

    match text {
        Plain(data) => output.push_str(&data.text),
        CustomEmoji(data) => output.push_str(&data.alternative_text),
        MathematicalExpression(data) => output.push_str(&data.expression),
        Icon(_) | Anchor(_) => {}
        Button(data) => append_rich_text_plain(&data.button.text, output),
        Diff(data) => append_rich_text_plain(&data.text, output),
        RichTexts(data) => {
            for child in &data.texts {
                append_rich_text_plain(child, output);
            }
        }
        Bold(data) => append_rich_text_plain(&data.text, output),
        Italic(data) => append_rich_text_plain(&data.text, output),
        Underline(data) => append_rich_text_plain(&data.text, output),
        Strikethrough(data) => append_rich_text_plain(&data.text, output),
        Spoiler(data) => append_rich_text_plain(&data.text, output),
        Subscript(data) => append_rich_text_plain(&data.text, output),
        Superscript(data) => append_rich_text_plain(&data.text, output),
        Marked(data) => append_rich_text_plain(&data.text, output),
        DateTime(data) => append_rich_text_plain(&data.text, output),
        Mention(data) => append_rich_text_plain(&data.text, output),
        Hashtag(data) => append_rich_text_plain(&data.text, output),
        Cashtag(data) => append_rich_text_plain(&data.text, output),
        BankCardNumber(data) => append_rich_text_plain(&data.text, output),
        TonAddress(data) => append_rich_text_plain(&data.text, output),
        BotCommand(data) => append_rich_text_plain(&data.text, output),
        Fixed(data) => append_rich_text_plain(&data.text, output),
        MentionName(data) => append_rich_text_plain(&data.text, output),
        Url(data) => append_rich_text_plain(&data.text, output),
        EmailAddress(data) => append_rich_text_plain(&data.text, output),
        PhoneNumber(data) => append_rich_text_plain(&data.text, output),
        Reference(data) => append_rich_text_plain(&data.text, output),
        ReferenceLink(data) => append_rich_text_plain(&data.text, output),
        AnchorLink(data) => append_rich_text_plain(&data.text, output),
    }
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
                | Hashtag | Cashtag | BotCommand | BankCardNumber | TonAddress | DateTime(_) => {
                    markup
                }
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

pub(super) fn link(uri: &str, contents: String) -> String {
    format!("<a href='{}'>{contents}</a>", escape(uri))
}

pub(super) fn escape(text: &str) -> String {
    glib::markup_escape_text(text).into()
}

#[derive(Clone, Debug)]
enum TelegramStyle {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Spoiler(usize),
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
    Button {
        label: String,
        style: tdlib::enums::ButtonStyle,
        action: tdlib::enums::InlineKeyboardButtonType,
    },
    Image {
        document: tdlib::types::Document,
        width: i32,
        height: i32,
    },
}

struct FlattenCtx<'a> {
    revealed_spoilers: &'a HashSet<usize>,
    next_spoiler_id: &'a mut usize,
    copy_texts: &'a mut Vec<String>,
    emit_button_segments: bool,
}

fn button_badge_markup(
    label: &str,
    style: &tdlib::enums::ButtonStyle,
    action: &tdlib::enums::InlineKeyboardButtonType,
    copy_texts: &mut Vec<String>,
) -> String {
    let (bg, fg) = match (style, action) {
        (tdlib::enums::ButtonStyle::Primary, _) => ("#7c5cd6", "#ffffff"),
        (tdlib::enums::ButtonStyle::Success, _) => ("#26a269", "#ffffff"),
        (tdlib::enums::ButtonStyle::Danger, _) => ("#c01c28", "#ffffff"),
        (tdlib::enums::ButtonStyle::Default, tdlib::enums::InlineKeyboardButtonType::Url(_)) => {
            ("#7c5cd6", "#ffffff")
        }
        (
            tdlib::enums::ButtonStyle::Default,
            tdlib::enums::InlineKeyboardButtonType::CopyText(_),
        ) => ("#26a269", "#ffffff"),
        _ => ("#4a4a52", "#ffffff"),
    };
    let escaped = escape(label);
    let badge = format!(
        "<span background='{bg}' foreground='{fg}' weight='bold' underline='none'>\u{00A0}{escaped}\u{00A0}</span>"
    );
    match action {
        tdlib::enums::InlineKeyboardButtonType::Url(url) => link(&url.url, badge),
        tdlib::enums::InlineKeyboardButtonType::User(user) => {
            link(&format!("tg://user?id={}", user.user_id), badge)
        }
        tdlib::enums::InlineKeyboardButtonType::CopyText(copy) => {
            let id = copy_texts.len();
            copy_texts.push(copy.text.clone());
            link(&format!("paper-plane-copy:{id}"), badge)
        }
        _ => badge,
    }
}

fn apply_telegram_styles(
    raw: &str,
    styles: &[TelegramStyle],
    revealed_spoilers: &HashSet<usize>,
) -> String {
    let hidden_spoiler = styles.iter().find_map(|style| match style {
        TelegramStyle::Spoiler(id) if !revealed_spoilers.contains(id) => Some(*id),
        _ => None,
    });
    let is_code = styles
        .iter()
        .any(|style| matches!(style, TelegramStyle::Fixed));

    let mut markup = if hidden_spoiler.is_some() {
        escape(&mask_spoiler(raw))
    } else if is_code {
        escape(raw)
    } else {
        math::inline_markup(raw)
    };

    for style in styles.iter().rev() {
        markup = match style {
            TelegramStyle::Bold => format!("<b>{markup}</b>"),
            TelegramStyle::Italic => format!("<i>{markup}</i>"),
            TelegramStyle::Underline => format!("<u>{markup}</u>"),
            TelegramStyle::Strikethrough => format!("<s>{markup}</s>"),
            TelegramStyle::Spoiler(id) if hidden_spoiler == Some(*id) => link(
                &format!("paper-plane-spoiler:{id}"),
                format!("<span underline='none' alpha='65%'>{markup}</span>"),
            ),
            TelegramStyle::Spoiler(_) => markup,
            TelegramStyle::Fixed => format!("<span font_family='monospace'>{markup}</span>"),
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

    markup
}

fn flatten_telegram_text(
    text: &tdlib::enums::RichText,
    styles: &[TelegramStyle],
    ctx: &mut FlattenCtx<'_>,
    output: &mut Vec<TelegramToken>,
) {
    use tdlib::enums::RichText::*;

    match text {
        Plain(data) => {
            let markup = apply_telegram_styles(&data.text, styles, ctx.revealed_spoilers);
            output.push(TelegramToken::Text {
                markup,
                plain: data.text.clone(),
            });
        }
        CustomEmoji(data) => {
            let markup =
                apply_telegram_styles(&data.alternative_text, styles, ctx.revealed_spoilers);
            output.push(TelegramToken::Text {
                markup,
                plain: data.alternative_text.clone(),
            });
        }
        MathematicalExpression(data) => {
            let mut markup = format!(
                "<span font_family='STIX Two Math, Cambria Math, serif'>{}</span>",
                math::equation_markup(&data.expression)
            );
            for style in styles.iter().rev() {
                markup = match style {
                    TelegramStyle::Bold => format!("<b>{markup}</b>"),
                    TelegramStyle::Italic => format!("<i>{markup}</i>"),
                    TelegramStyle::Link(uri) => link(uri, markup),
                    _ => markup,
                };
            }
            output.push(TelegramToken::Text {
                markup,
                plain: data.expression.clone(),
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
                flatten_telegram_text(child, styles, ctx, output);
            }
        }
        Bold(data) => with_style(&data.text, styles, TelegramStyle::Bold, ctx, output),
        Italic(data) => with_style(&data.text, styles, TelegramStyle::Italic, ctx, output),
        Underline(data) => with_style(&data.text, styles, TelegramStyle::Underline, ctx, output),
        Strikethrough(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Strikethrough,
            ctx,
            output,
        ),
        Spoiler(data) => {
            let id = *ctx.next_spoiler_id;
            *ctx.next_spoiler_id += 1;
            with_style(&data.text, styles, TelegramStyle::Spoiler(id), ctx, output);
        }
        Fixed(data) => with_style(&data.text, styles, TelegramStyle::Fixed, ctx, output),
        Subscript(data) => with_style(&data.text, styles, TelegramStyle::Subscript, ctx, output),
        Superscript(data) => {
            with_style(&data.text, styles, TelegramStyle::Superscript, ctx, output)
        }
        Marked(data) => with_style(&data.text, styles, TelegramStyle::Marked, ctx, output),
        DateTime(data) => with_style(&data.text, styles, TelegramStyle::Underline, ctx, output),
        Mention(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Link(format!(
                "tg://resolve?domain={}",
                data.username.trim_start_matches('@')
            )),
            ctx,
            output,
        ),
        MentionName(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Link(format!("tg://user?id={}", data.user_id)),
            ctx,
            output,
        ),
        Hashtag(data) => flatten_telegram_text(&data.text, styles, ctx, output),
        Cashtag(data) => flatten_telegram_text(&data.text, styles, ctx, output),
        BotCommand(data) => flatten_telegram_text(&data.text, styles, ctx, output),
        BankCardNumber(data) => flatten_telegram_text(&data.text, styles, ctx, output),
        TonAddress(data) => flatten_telegram_text(&data.text, styles, ctx, output),
        Url(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Link(data.url.clone()),
            ctx,
            output,
        ),
        EmailAddress(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Link(format!("mailto:{}", data.email_address)),
            ctx,
            output,
        ),
        PhoneNumber(data) => with_style(
            &data.text,
            styles,
            TelegramStyle::Link(format!("tel:{}", data.phone_number)),
            ctx,
            output,
        ),
        Reference(data) => with_style(&data.text, styles, TelegramStyle::Underline, ctx, output),
        ReferenceLink(data) => {
            if data.url.is_empty() {
                with_style(&data.text, styles, TelegramStyle::Superscript, ctx, output);
            } else {
                with_style(
                    &data.text,
                    styles,
                    TelegramStyle::Link(data.url.clone()),
                    ctx,
                    output,
                );
            }
        }
        AnchorLink(data) => {
            if data.url.is_empty() {
                flatten_telegram_text(&data.text, styles, ctx, output);
            } else {
                with_style(
                    &data.text,
                    styles,
                    TelegramStyle::Link(data.url.clone()),
                    ctx,
                    output,
                );
            }
        }
        Button(data) => {
            let label = rich_text_plain(&data.button.text);
            if ctx.emit_button_segments {
                output.push(TelegramToken::Button {
                    label,
                    style: data.button.style.clone(),
                    action: data.button.r#type.clone(),
                });
            } else {
                let markup = button_badge_markup(
                    &label,
                    &data.button.style,
                    &data.button.r#type,
                    ctx.copy_texts,
                );
                output.push(TelegramToken::Text {
                    markup,
                    plain: label,
                });
            }
        }
        Diff(data) => {
            with_style(
                &data.old_text,
                styles,
                TelegramStyle::Strikethrough,
                ctx,
                output,
            );
            output.push(TelegramToken::Text {
                markup: " ".into(),
                plain: " ".into(),
            });
            with_style(&data.text, styles, TelegramStyle::Marked, ctx, output);
        }
    }
}

fn with_style(
    text: &tdlib::enums::RichText,
    styles: &[TelegramStyle],
    style: TelegramStyle,
    ctx: &mut FlattenCtx<'_>,
    output: &mut Vec<TelegramToken>,
) {
    let mut child_styles = styles.to_vec();
    child_styles.push(style);
    flatten_telegram_text(text, &child_styles, ctx, output);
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
