//! Colors and characters, and what is left of them on simpler terminals.
//!
//! Everything is drawn in full color with the characters of a modern terminal.
//! [`Look::finish`] then turns the finished screen into what this one can show.

use ratatui::buffer::Buffer;
use ratatui::style::Color;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use wisak::session::Mood;

type Rgb = (u8, u8, u8);

// The same colors as the window (theme.rs).
pub const BG: Color = Color::Rgb(0x0f, 0x13, 0x1a);
pub const CARD: Color = Color::Rgb(0x18, 0x1e, 0x28);
pub const BORDER: Color = Color::Rgb(0x34, 0x3e, 0x4f);
pub const BUTTON: Color = Color::Rgb(0x26, 0x2e, 0x3b);
pub const SELECTED: Color = Color::Rgb(0x2a, 0x49, 0x73);
pub const TEXT: Color = Color::Rgb(0xe6, 0xea, 0xf0);
pub const MUTED: Color = Color::Rgb(0x8a, 0x94, 0xa6);
pub const BLUE: Color = Color::Rgb(0x4c, 0x9a, 0xff);
pub const GREEN: Color = Color::Rgb(0x34, 0xd3, 0x99);
pub const AMBER: Color = Color::Rgb(0xfb, 0xbf, 0x24);
pub const RED: Color = Color::Rgb(0xf8, 0x71, 0x71);

/// Colors that tell networks apart, each with its stand-in among the 16 basic
/// colors.
const SERIES: [(Color, Color); 12] = [
    (BLUE, Color::LightBlue),
    (Color::Rgb(0xfb, 0x92, 0x3c), Color::Yellow),
    (GREEN, Color::LightGreen),
    (Color::Rgb(0xf4, 0x72, 0xb6), Color::LightMagenta),
    (AMBER, Color::LightYellow),
    (Color::Rgb(0xa7, 0x8b, 0xfa), Color::Magenta),
    (Color::Rgb(0x22, 0xd3, 0xee), Color::LightCyan),
    (RED, Color::LightRed),
    (Color::Rgb(0xa3, 0xe6, 0x35), Color::Green),
    (Color::Rgb(0xd6, 0xa5, 0x7a), Color::Red),
    (Color::Rgb(0xe8, 0x79, 0xf9), Color::Cyan),
    (Color::Rgb(0xcb, 0xd5, 0xe1), Color::White),
];

pub fn series(i: usize) -> Color {
    SERIES[i % SERIES.len()].0
}

pub fn mood(m: Mood) -> Color {
    match m {
        Mood::Good => GREEN,
        Mood::Warn => AMBER,
        Mood::Bad => RED,
        Mood::Quiet => MUTED,
    }
}

/// `over` painted on `under` with this much of it showing.
pub fn mix(under: Color, over: Color, share: f32) -> Color {
    let (Some(a), Some(b)) = (rgb(under), rgb(over)) else { return over };
    let one = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * share) as u8;
    Color::Rgb(one(a.0, b.0), one(a.1, b.1), one(a.2, b.2))
}

fn rgb(c: Color) -> Option<Rgb> {
    match c {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    Full,
    Indexed,
    Basic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub depth: Depth,
    /// Only characters that nearly every font has.
    pub plain: bool,
    /// The Linux text console, whose fonts have no more than 512 characters:
    /// no Chinese, Japanese or Korean.
    pub console: bool,
}

impl Look {
    pub fn detect(plain: bool) -> Look {
        let var = |name| std::env::var(name).unwrap_or_default();
        Look::of(plain, cfg!(windows), &var("TERM"), &var("COLORTERM"))
    }

    fn of(plain: bool, windows: bool, term: &str, colorterm: &str) -> Look {
        let console = term == "linux";
        let depth = if plain || console {
            Depth::Basic
        } else if windows || matches!(colorterm, "truecolor" | "24bit") || term.contains("direct") {
            Depth::Full
        } else if term.contains("256color") {
            Depth::Indexed
        } else {
            Depth::Basic
        };
        Look { depth, plain: plain || console, console }
    }

    /// How strongly areas are filled: dark shades look alike with fewer
    /// colors. Zero where there are no shades at all.
    pub fn shades(&self) -> f32 {
        match self.depth {
            Depth::Full => 1.0,
            Depth::Indexed => 1.8,
            Depth::Basic => 0.0,
        }
    }

    /// Turn the finished screen into what this terminal can show.
    pub fn finish(&self, buf: &mut Buffer) {
        for cell in &mut buf.content {
            cell.fg = self.color(cell.fg, true);
            cell.bg = self.color(cell.bg, false);
            if self.plain
                && let Some(c) = cell.symbol().chars().next()
            {
                let simple = simplify(c);
                let simple = if self.console && !on_console(simple) { '?' } else { simple };
                if simple != c || cell.symbol().chars().nth(1).is_some() {
                    cell.set_char(simple);
                }
            }
        }
    }

    fn color(&self, c: Color, front: bool) -> Color {
        let Some(value) = rgb(c) else { return c };
        match self.depth {
            Depth::Full => c,
            Depth::Indexed if c == SELECTED => Color::Indexed(24),
            Depth::Indexed => Color::Indexed(indexed(value)),
            // Shades do not survive, so only the selection stands out.
            Depth::Basic if !front => match c {
                SELECTED => Color::Blue,
                _ => Color::Black,
            },
            Depth::Basic => match c {
                TEXT => Color::White,
                MUTED => Color::Gray,
                BORDER => Color::DarkGray,
                _ => {
                    let apart = |(s, _): &&(Color, Color)| rgb(*s).map_or(0, |s| apart(s, value));
                    SERIES.iter().min_by_key(apart).map_or(Color::Gray, |(_, basic)| *basic)
                }
            },
        }
    }
}

fn apart(a: Rgb, b: Rgb) -> u32 {
    let one = |a: u8, b: u8| u32::from(a.abs_diff(b)).pow(2);
    one(a.0, b.0) + one(a.1, b.1) + one(a.2, b.2)
}

/// Nearest of the 240 fixed colors of a 256-color terminal.
fn indexed(c: Rgb) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| (0..6u8).min_by_key(|i| STEPS[usize::from(*i)].abs_diff(v)).unwrap_or(0);
    let (r, g, b) = (near(c.0), near(c.1), near(c.2));
    let cube = (STEPS[usize::from(r)], STEPS[usize::from(g)], STEPS[usize::from(b)]);
    let mean = (u32::from(c.0) + u32::from(c.1) + u32::from(c.2)) / 3;
    let step = (mean.saturating_sub(3) / 10).min(23) as u8;
    let gray = 8 + 10 * step;
    // Gray is often nearer to a dark color, but would lose which one it was.
    let colorful = c.0.max(c.1).max(c.2) - c.0.min(c.1).min(c.2) > 60;
    if !colorful && apart((gray, gray, gray), c) < apart(cube, c) {
        232 + step
    } else {
        16 + 36 * r + 6 * g + b
    }
}

/// The closest character among those of the original PC, or `c` itself.
fn simplify(c: char) -> char {
    match c {
        '╭' => '┌',
        '╮' => '┐',
        '╰' => '└',
        '╯' => '┘',
        '━' | '╸' => '═',
        '┈' => '·',
        '▁' | '▂' | '▃' => '_',
        '▄' | '▅' | '▆' | '▇' => '█',
        '●' => '*',
        '…' => '.',
        '–' | '−' => '-',
        '“' | '”' => '"',
        '‘' | '’' => '\'',
        '↑' => '^',
        '↓' => 'v',
        '←' => '<',
        '→' => '>',
        '×' => 'x',
        _ => c,
    }
}

/// Characters in the fonts Debian and Raspberry Pi OS set up for the console.
fn on_console(c: char) -> bool {
    matches!(c, ' '..='~' | '\u{a0}'..='\u{ff}' | '─' | '│' | '┌' | '┐' | '└' | '┘' | '═')
        || matches!(c, '█' | '░')
}

/// Screen columns a text takes.
pub fn width(s: &str) -> usize {
    s.width()
}

/// Names come from strangers: leave out characters that have no width of their
/// own or change the direction of the text, which would tear the layout.
pub fn tidy(s: &str) -> String {
    let odd = |c: char| {
        matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
            || matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ad}' | '\u{61c}')
            || c.is_control()
    };
    s.chars().filter(|c| !odd(*c)).collect()
}

/// Cut to `max` columns, with "…" when something is missing.
pub fn cut(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.into();
    }
    let mut out = String::new();
    let mut used = 1;
    for c in s.chars() {
        used += c.width().unwrap_or(0);
        if used > max {
            break;
        }
        out.push(c);
    }
    if max > 0 {
        out.push('…');
    }
    out
}

/// Break a text into lines of at most `max` columns: between words, and
/// between any two Chinese or Japanese characters except before punctuation.
pub fn wrap(s: &str, max: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for piece in pieces(s) {
        if width(&line) + width(piece.trim_end()) > max && !line.is_empty() {
            lines.push(std::mem::take(&mut line).trim_end().to_string());
        }
        // A single word longer than the line.
        let mut piece = piece;
        while width(piece.trim_end()) > max {
            let mut used = 0;
            let fits = |c: &char| {
                used += c.width().unwrap_or(0);
                used <= max
            };
            let end: usize = piece.chars().take_while(fits).map(char::len_utf8).sum();
            if end == 0 {
                return lines;
            }
            lines.push(piece[..end].into());
            piece = &piece[end..];
        }
        line.push_str(piece);
    }
    if !line.trim_end().is_empty() {
        lines.push(line.trim_end().to_string());
    }
    lines
}

/// The parts a line may be broken between; spaces belong to the part before.
fn pieces(s: &str) -> Vec<&str> {
    // Korean puts spaces between words, so it breaks like English.
    let ideograph = |c: char| c.width() == Some(2) && !('\u{ac00}'..='\u{d7a3}').contains(&c);
    let closing = |c: char| "，。、：；！？）」』…,.;:!?)”’".contains(c);
    let opening = |c: char| "（「『(“‘".contains(c);
    let mut found = Vec::new();
    let mut start = 0;
    let mut last: Option<char> = None;
    for (i, c) in s.char_indices() {
        if let Some(l) = last {
            let cjk = ideograph(l) || ideograph(c);
            let here = l == ' ' && c != ' ' || cjk && c != ' ' && !closing(c) && !opening(l);
            if here {
                found.push(&s[start..i]);
                start = i;
            }
        }
        last = Some(c);
    }
    found.push(&s[start..]);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    #[test]
    fn terminals_get_what_they_can_show() {
        let depth = |windows, term, color| Look::of(false, windows, term, color).depth;
        assert_eq!(depth(true, "", ""), Depth::Full);
        assert_eq!(depth(false, "xterm-256color", "truecolor"), Depth::Full);
        assert_eq!(depth(false, "xterm-256color", ""), Depth::Indexed);
        assert_eq!(depth(false, "vt100", ""), Depth::Basic);
        assert!(Look::of(false, false, "linux", "").console);
        assert!(!Look::of(true, false, "xterm-256color", "truecolor").console);
    }

    #[test]
    fn the_console_only_gets_characters_it_has() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 12, 1));
        buf.set_string(0, 0, "╭━▂鄰居 Aé–…", Style::new().fg(TEXT).bg(CARD));
        Look::of(false, false, "linux", "").finish(&mut buf);
        let text: String = buf.content.iter().map(|c| c.symbol()).collect();
        assert_eq!(text, "┌═_? ?  Aé-.");
        assert_eq!((buf.content[0].fg, buf.content[0].bg), (Color::White, Color::Black));
    }

    #[test]
    fn colors_find_their_nearest_index() {
        assert_eq!(indexed((255, 0, 0)), 196);
        assert_eq!(indexed((0x18, 0x1e, 0x28)), 234);
        assert_eq!(indexed((255, 255, 255)), 231);
    }

    #[test]
    fn wraps_words_and_ideographs() {
        assert_eq!(wrap("move to channel 11", 8), ["move to", "channel", "11"]);
        assert_eq!(wrap("建議改到頻道。", 12), ["建議改到頻", "道。"]);
        assert_eq!(wrap("以 80 MHz 頻寬評估", 10), ["以 80 MHz", "頻寬評估"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("", 4), Vec::<String>::new());
        assert_eq!(wrap("頻", 1), Vec::<String>::new());
    }

    #[test]
    fn names_cannot_tear_the_layout() {
        assert_eq!(tidy("a\u{202e}b\u{200d}\u{fe0f}c"), "abc");
        assert_eq!(cut("鄰居的網路", 6), "鄰居…");
        assert_eq!(cut("abc", 3), "abc");
    }
}
