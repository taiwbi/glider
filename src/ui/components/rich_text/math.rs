//! Small, dependency-free TeX-to-Pango renderer.
//!
//! Telegram doesn't have a math entity. In practice equations arrive either in a
//! fenced `math`/`latex` code entity or between `$...$` / `$$...$$` delimiters.
//! Pulling a browser engine into every chat row would be prohibitively expensive,
//! so this module supports the useful presentation subset locally and leaves
//! unknown commands readable instead of dropping content.

use gtk::glib;

pub(super) fn inline_markup(text: &str) -> String {
    let mut output = String::new();
    let mut rest = text;

    while let Some(start) = find_unescaped(rest, '$') {
        output.push_str(&escape(&rest[..start]));

        // `$$...$$` is handled as a block by the document parser.
        if rest[start..].starts_with("$$") {
            output.push_str("$$");
            rest = &rest[start + 2..];
            continue;
        }

        let equation = &rest[start + 1..];
        let Some(end) = find_unescaped(equation, '$') else {
            output.push('$');
            rest = equation;
            break;
        };

        if end == 0 {
            output.push_str("$$");
            rest = &equation[1..];
            continue;
        }

        output.push_str("<span font_family='STIX Two Math, Cambria Math, serif'>");
        output.push_str(&equation_markup(&equation[..end]));
        output.push_str("</span>");
        rest = &equation[end + 1..];
    }

    output.push_str(&escape(rest));
    output
}

pub(super) fn equation_markup(source: &str) -> String {
    Parser::new(source).parse_until(None)
}

fn find_unescaped(text: &str, needle: char) -> Option<usize> {
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if ch == needle && !escaped {
            return Some(index);
        }
        escaped = ch == '\\' && !escaped;
        if ch != '\\' {
            escaped = false;
        }
    }
    None
}

fn escape(text: &str) -> String {
    glib::markup_escape_text(text).into()
}

struct Parser<'a> {
    chars: Vec<char>,
    position: usize,
    _source: &'a str,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            chars: source.chars().collect(),
            position: 0,
            _source: source,
        }
    }

    fn parse_until(&mut self, stop: Option<char>) -> String {
        let mut output = String::new();

        while let Some(ch) = self.peek() {
            if Some(ch) == stop {
                self.position += 1;
                break;
            }

            match ch {
                '\\' => {
                    self.position += 1;
                    output.push_str(&self.parse_command());
                }
                '^' | '_' => {
                    self.position += 1;
                    let value = self.parse_atom();
                    let rise = if ch == '^' { 6500 } else { -3500 };
                    output.push_str(&format!(
                        "<span rise='{rise}' size='smaller'>{value}</span>"
                    ));
                }
                '{' => {
                    self.position += 1;
                    output.push_str(&self.parse_until(Some('}')));
                }
                '}' => {
                    // Keep malformed input visible.
                    self.position += 1;
                    output.push('}');
                }
                _ => {
                    self.position += 1;
                    output.push_str(&escape(&ch.to_string()));
                }
            }
        }

        output
    }

    fn parse_command(&mut self) -> String {
        let start = self.position;
        while self.peek().is_some_and(char::is_alphabetic) {
            self.position += 1;
        }

        if start == self.position {
            return match self.next() {
                Some(',' | ';') => "\u{2009}".into(),
                Some('!') => "\u{200A}".into(),
                Some(ch) => escape(&ch.to_string()),
                None => "\\".into(),
            };
        }

        let command: String = self.chars[start..self.position].iter().collect();
        match command.as_str() {
            "frac" | "dfrac" | "tfrac" => {
                let numerator = self.parse_atom();
                let denominator = self.parse_atom();
                format!(
                    "<span rise='4500' size='smaller'>{numerator}</span>⁄<span rise='-2500' size='smaller'>{denominator}</span>"
                )
            }
            "sqrt" => format!("√({})", self.parse_atom()),
            "text" | "mathrm" | "operatorname" => self.parse_atom(),
            "mathbf" | "boldsymbol" => format!("<b>{}</b>", self.parse_atom()),
            "mathit" => format!("<i>{}</i>", self.parse_atom()),
            "mathbb" | "mathcal" => {
                format!("<span font_family='serif'>{}</span>", self.parse_atom())
            }
            "left" | "right" => self
                .next()
                .map(|ch| escape(&ch.to_string()))
                .unwrap_or_default(),
            "quad" => "\u{2003}".into(),
            "qquad" => "\u{2003}\u{2003}".into(),
            _ => command_symbol(&command)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("\\{}", escape(&command))),
        }
    }

    fn parse_atom(&mut self) -> String {
        self.skip_spaces();
        match self.peek() {
            Some('{') => {
                self.position += 1;
                self.parse_until(Some('}'))
            }
            Some('\\') => {
                self.position += 1;
                self.parse_command()
            }
            Some(ch) => {
                self.position += 1;
                escape(&ch.to_string())
            }
            None => String::new(),
        }
    }

    fn skip_spaces(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.position += 1;
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.position).copied()
    }

    fn next(&mut self) -> Option<char> {
        let result = self.peek();
        self.position += usize::from(result.is_some());
        result
    }
}

fn command_symbol(command: &str) -> Option<&'static str> {
    Some(match command {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" | "varpi" => "π",
        "rho" | "varrho" => "ρ",
        "sigma" | "varsigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "iint" => "∬",
        "oint" => "∮",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "pm" => "±",
        "mp" => "∓",
        "times" => "×",
        "div" => "÷",
        "cdot" => "·",
        "le" | "leq" => "≤",
        "ge" | "geq" => "≥",
        "ne" | "neq" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "propto" => "∝",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "supset" => "⊃",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "forall" => "∀",
        "exists" => "∃",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" => "⇔",
        "ldots" | "dots" => "…",
        "cdots" => "⋯",
        "therefore" => "∴",
        "because" => "∵",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_useful_tex_subset() {
        let output = equation_markup(r"\frac{x^2}{\sqrt{\alpha + 1}}");
        assert!(output.contains('⁄'));
        assert!(output.contains('α'));
        assert!(output.contains("rise='6500'"));
    }

    #[test]
    fn preserves_unknown_commands() {
        assert_eq!(equation_markup(r"\mystery"), r"\mystery");
    }
}
