//! A text subtitle track's events, and writing them out as WebVTT (drawn by
//! the player) or as an ASS script.
//!
//! Events keep the markup they came with: SRT's HTML-like tags, a line of
//! an ASS script, or WebVTT cue text. The WebVTT written keeps italics,
//! bold and underline, as ffmpeg's conversion did.

use std::collections::HashMap;
use std::fmt::Write as _;

/// The markup of a track's events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Markup {
    /// SRT: text with `<i>`, `<b>`, `<u>` and `<font>` tags.
    Srt,
    /// ASS or SSA, as Matroska stores it: "ReadOrder, Layer, Style, Name,
    /// MarginL, MarginR, MarginV, Effect, Text".
    Ass,
    /// WebVTT cue text.
    WebVtt,
}

impl Markup {
    /// The markup of a codec, by ffmpeg's name.
    pub fn of_codec(codec: &str) -> Markup {
        match codec {
            "ass" | "ssa" => Markup::Ass,
            "webvtt" => Markup::WebVtt,
            _ => Markup::Srt,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Milliseconds on the player's timeline.
    pub start: i64,
    pub end: i64,
    pub text: String,
}

/// The events of one track, in the order they were found.
#[derive(Debug, Clone)]
pub struct TrackText {
    pub markup: Markup,
    /// The script header of ASS tracks: everything before the events.
    pub header: Option<String>,
    pub events: Vec<Event>,
}

impl TrackText {
    pub fn new(markup: Markup, header: Option<String>) -> Self {
        Self {
            markup,
            header,
            events: Vec::new(),
        }
    }

    /// The events by start time, each once: reading a file in two parts
    /// can find some twice.
    fn sorted(&self) -> Vec<&Event> {
        let mut events: Vec<&Event> = self.events.iter().collect();
        events.sort_by(|a, b| (a.start, a.end, &a.text).cmp(&(b.start, b.end, &b.text)));
        events.dedup();
        events
    }

    /// The track as a WebVTT file.
    pub fn webvtt(&self) -> String {
        let styles = match self.markup {
            Markup::Ass => ass_styles(self.header.as_deref().unwrap_or("")),
            _ => HashMap::new(),
        };
        // Laid out as ffmpeg writes it.
        let mut out = String::from("WEBVTT\n");
        for event in self.sorted() {
            let text = match self.markup {
                Markup::Srt => srt_to_vtt(&event.text),
                Markup::Ass => ass_to_vtt(&event.text, &styles),
                Markup::WebVtt => clean_lines(&event.text),
            };
            if text.is_empty() || event.end <= event.start {
                continue;
            }
            let _ = write!(
                out,
                "\n{} --> {}\n{text}\n",
                vtt_time(event.start),
                vtt_time(event.end)
            );
        }
        out
    }

    /// The track as an ASS script, for ASS and SSA tracks.
    pub fn ass(&self) -> Option<String> {
        if self.markup != Markup::Ass {
            return None;
        }
        let header = self.header.as_deref()?;
        let mut out = header.replace("\r\n", "\n");
        if !out.ends_with('\n') {
            out.push('\n');
        }
        let mut events: Vec<(i64, &Event, Vec<&str>)> = self
            .sorted()
            .into_iter()
            .map(|event| {
                let fields: Vec<&str> = event.text.splitn(9, ',').collect();
                let order = fields[0].trim().parse().unwrap_or(i64::MAX);
                (order, event, fields)
            })
            .filter(|(_, _, fields)| fields.len() == 9)
            .collect();
        events.sort_by_key(|(order, event, _)| (*order, event.start));
        for (_, event, fields) in events {
            let _ = writeln!(
                out,
                "Dialogue: {},{},{},{}",
                fields[1],
                ass_time(event.start),
                ass_time(event.end),
                fields[2..].join(",")
            );
        }
        Some(out)
    }
}

/// "mm:ss.ttt", with hours in front when there are any, as ffmpeg writes.
fn vtt_time(ms: i64) -> String {
    let ms = ms.max(0);
    let (hours, rest) = (ms / 3_600_000, ms % 3_600_000);
    let (minutes, rest) = (rest / 60_000, rest % 60_000);
    let (seconds, millis) = (rest / 1000, rest % 1000);
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
    } else {
        format!("{minutes:02}:{seconds:02}.{millis:03}")
    }
}

/// "h:mm:ss.cc".
fn ass_time(ms: i64) -> String {
    let cs = (ms.max(0) + 5) / 10;
    let (hours, rest) = (cs / 360_000, cs % 360_000);
    let (minutes, rest) = (rest / 6000, rest % 6000);
    let (seconds, cents) = (rest / 100, rest % 100);
    format!("{hours}:{minutes:02}:{seconds:02}.{cents:02}")
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

/// Trims each line and drops empty ones: an empty line would end the cue.
fn clean_lines(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Which of italic, bold and underline are on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    italic: bool,
    bold: bool,
    underline: bool,
}

impl Style {
    fn has(self, tag: char) -> bool {
        match tag {
            'i' => self.italic,
            'b' => self.bold,
            _ => self.underline,
        }
    }
}

/// Writes text runs with WebVTT tags, opening and closing them as the
/// style changes and keeping them nested.
#[derive(Default)]
struct VttWriter {
    out: String,
    /// Tags open, innermost last.
    open: Vec<char>,
}

impl VttWriter {
    fn text(&mut self, text: &str, style: Style) {
        if text.is_empty() {
            return;
        }
        // Close down to the outermost tag that has to go, then open again
        // what stays and what's new.
        let keep = self
            .open
            .iter()
            .position(|&tag| !style.has(tag))
            .unwrap_or(self.open.len());
        while self.open.len() > keep {
            let tag = self.open.pop().unwrap();
            let _ = write!(self.out, "</{tag}>");
        }
        for tag in ['i', 'b', 'u'] {
            if style.has(tag) && !self.open.contains(&tag) {
                let _ = write!(self.out, "<{tag}>");
                self.open.push(tag);
            }
        }
        escape(text, &mut self.out);
    }

    fn finish(mut self) -> String {
        while let Some(tag) = self.open.pop() {
            let _ = write!(self.out, "</{tag}>");
        }
        clean_lines(&self.out)
    }
}

/// SRT text to WebVTT cue text: `<i>`, `<b>` and `<u>` stay, other tags
/// and ASS-style `{\an8}` codes go.
pub fn srt_to_vtt(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut writer = VttWriter::default();
    let mut style = Style::default();
    let mut depth = (0u32, 0u32, 0u32);
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let next = rest.find(['<', '{']).unwrap_or(rest.len());
        writer.text(&rest[..next], style);
        rest = &rest[next..];
        if rest.is_empty() {
            break;
        }
        if rest.starts_with("{\\") {
            match rest.find('}') {
                Some(end) => rest = &rest[end + 1..],
                None => {
                    writer.text(rest, style);
                    break;
                }
            }
            continue;
        }
        if rest.starts_with('{') {
            writer.text("{", style);
            rest = &rest[1..];
            continue;
        }
        // A tag, if it looks like one.
        let tag = rest.find('>').map(|end| &rest[1..end]).filter(|inner| {
            let name = inner.trim_start_matches('/');
            name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && !inner.contains('<')
        });
        let Some(inner) = tag else {
            writer.text("<", style);
            rest = &rest[1..];
            continue;
        };
        rest = &rest[inner.len() + 2..];
        let closing = inner.starts_with('/');
        let name = inner
            .trim_start_matches('/')
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let counter = match name.as_str() {
            "i" => &mut depth.0,
            "b" => &mut depth.1,
            "u" => &mut depth.2,
            _ => continue,
        };
        *counter = if closing {
            counter.saturating_sub(1)
        } else {
            *counter + 1
        };
        style = Style {
            italic: depth.0 > 0,
            bold: depth.1 > 0,
            underline: depth.2 > 0,
        };
    }
    writer.finish()
}

/// Italic, bold and underline of each style in an ASS header, by name.
fn ass_styles(header: &str) -> HashMap<String, Style> {
    let mut styles = HashMap::new();
    let mut format: Vec<String> = Vec::new();
    let mut in_styles = false;
    for line in header.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_styles = line.to_ascii_lowercase().contains("styles]");
            continue;
        }
        if !in_styles {
            continue;
        }
        if let Some(fields) = line.strip_prefix("Format:") {
            format = fields
                .split(',')
                .map(|f| f.trim().to_ascii_lowercase())
                .collect();
        } else if let Some(values) = line.strip_prefix("Style:") {
            let values: Vec<&str> = values.split(',').map(str::trim).collect();
            let flag = |name: &str| {
                format
                    .iter()
                    .position(|f| f == name)
                    .and_then(|i| values.get(i))
                    .and_then(|v| v.parse::<i64>().ok())
                    .is_some_and(|v| v != 0)
            };
            if let Some(name) = values.first() {
                styles.insert(
                    name.to_string(),
                    Style {
                        italic: flag("italic"),
                        bold: flag("bold"),
                        underline: flag("underline"),
                    },
                );
            }
        }
    }
    styles
}

fn style_named(styles: &HashMap<String, Style>, name: &str) -> Style {
    let name = name.trim().trim_start_matches('*');
    styles
        .get(name)
        .or_else(|| styles.get("Default"))
        .copied()
        .unwrap_or_default()
}

/// One ASS event as Matroska stores it to WebVTT cue text: override codes
/// go except italic, bold and underline; drawings go.
fn ass_to_vtt(event: &str, styles: &HashMap<String, Style>) -> String {
    let fields: Vec<&str> = event.splitn(9, ',').collect();
    let (style_name, text) = match fields.as_slice() {
        [_, _, style, _, _, _, _, _, text] => (*style, *text),
        _ => ("", event),
    };
    let base = style_named(styles, style_name);
    let mut style = base;
    let mut drawing = false;
    let mut writer = VttWriter::default();
    let mut run = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                let mut block = String::new();
                let mut closed = false;
                for c in chars.by_ref() {
                    if c == '}' {
                        closed = true;
                        break;
                    }
                    block.push(c);
                }
                if !closed {
                    // Not an override block after all.
                    run.push('{');
                    run.push_str(&block);
                    continue;
                }
                if !drawing {
                    writer.text(&run, style);
                }
                run.clear();
                for tag in block.split('\\').skip(1) {
                    let tag = tag.trim();
                    let number = |rest: &str| rest.trim().parse::<i64>().ok();
                    if let Some(rest) = tag.strip_prefix('i')
                        && let Some(value) = number(rest)
                    {
                        style.italic = value != 0;
                    } else if let Some(rest) = tag.strip_prefix('b')
                        && let Some(value) = number(rest)
                    {
                        style.bold = value == 1 || value >= 600;
                    } else if let Some(rest) = tag.strip_prefix('u')
                        && let Some(value) = number(rest)
                    {
                        style.underline = value != 0;
                    } else if let Some(rest) = tag.strip_prefix('p')
                        && let Some(value) = number(rest)
                    {
                        drawing = value > 0;
                    } else if let Some(name) = tag.strip_prefix('r') {
                        style = if name.is_empty() {
                            base
                        } else {
                            style_named(styles, name)
                        };
                    }
                }
            }
            '\\' if matches!(chars.peek(), Some('N' | 'n' | 'h')) => {
                match chars.next() {
                    Some('N') => run.push('\n'),
                    Some('h') => run.push('\u{a0}'),
                    // A soft line break: the renderer decides.
                    _ => run.push(' '),
                }
            }
            c => run.push(c),
        }
    }
    if !drawing {
        writer.text(&run, style);
    }
    writer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "[Script Info]\r\nScriptType: v4.00+\r\n\r\n[V4+ Styles]\r\n\
        Format: Name, Fontname, Fontsize, Bold, Italic, Underline\r\n\
        Style: Default,Arial,60,0,0,0\r\nStyle: Sign,Arial,40,-1,-1,0\r\n\r\n\
        [Events]\r\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\r\n";

    fn event(start: i64, end: i64, text: &str) -> Event {
        Event {
            start,
            end,
            text: text.into(),
        }
    }

    #[test]
    fn converts_srt_markup() {
        assert_eq!(srt_to_vtt("Hello <i>there</i>"), "Hello <i>there</i>");
        assert_eq!(
            srt_to_vtt("{\\an8}<font color=\"#ffff00\">Top</font>\r\n<B>two</B>"),
            "Top\n<b>two</b>"
        );
        assert_eq!(
            srt_to_vtt("Tom & Jerry <3 -> a<b"),
            "Tom &amp; Jerry &lt;3 -&gt; a&lt;b"
        );
        assert_eq!(srt_to_vtt("<i>one\n\ntwo</i>"), "<i>one\ntwo</i>");
        assert_eq!(srt_to_vtt("<i></i> "), "");
        assert_eq!(srt_to_vtt("a --> b {not a tag}"), "a --&gt; b {not a tag}");
    }

    #[test]
    fn converts_ass_events() {
        let styles = ass_styles(HEADER);
        let vtt = |text: &str| ass_to_vtt(text, &styles);
        assert_eq!(
            vtt("0,0,Default,,0,0,0,,{\\i1}Ass{\\i0}\\Nsecond"),
            "<i>Ass</i>\nsecond"
        );
        assert_eq!(
            vtt("1,0,Sign,,0,0,0,,Sign\\hhere"),
            "<i><b>Sign\u{a0}here</b></i>"
        );
        assert_eq!(vtt("2,0,Sign,,0,0,0,,A{\\rDefault}B"), "<i><b>A</b></i>B");
        assert_eq!(vtt("2,0,Sign,,0,0,0,,{\\i0}A{\\r}B"), "<b>A<i>B</i></b>");
        assert_eq!(
            vtt("2,0,Sign,,0,0,0,,A{\\b0}B{\\u1}C"),
            "<i><b>A</b>B<u>C</u></i>"
        );
        assert_eq!(
            vtt("3,0,Default,,0,0,0,,{\\pos(10,10)\\bord2\\b1}Bold{\\b0} soft\\nbreak"),
            "<b>Bold</b> soft break"
        );
        assert_eq!(vtt("4,0,Default,,0,0,0,,{\\p1}m 0 0 l 10 10{\\p0}"), "");
        assert_eq!(
            vtt("5,0,Default,,0,0,0,,Comma, kept {brace"),
            "Comma, kept {brace"
        );
        assert_eq!(vtt("6,0,*Default,,0,0,0,,{comment}x<y"), "x&lt;y");
    }

    #[test]
    fn writes_webvtt() {
        let mut track = TrackText::new(Markup::Srt, None);
        track.events.push(event(3_723_004, 3_724_000, "Late"));
        track.events.push(event(1_000, 2_500, "First"));
        track.events.push(event(1_000, 2_500, "First"));
        track.events.push(event(5_000, 5_000, "Empty"));
        assert_eq!(
            track.webvtt(),
            "WEBVTT\n\n00:01.000 --> 00:02.500\nFirst\n\n01:02:03.004 --> 01:02:04.000\nLate\n"
        );
    }

    #[test]
    fn writes_ass_in_read_order() {
        let mut track = TrackText::new(Markup::Ass, Some(HEADER.into()));
        track.events.push(event(
            2_000,
            3_000,
            "1,0,Default,,0,0,0,,Second, with comma",
        ));
        track
            .events
            .push(event(1_234, 2_000, "0,1,Sign,Bob,10,20,30,fx,First"));
        let ass = track.ass().unwrap();
        assert!(
            ass.starts_with("[Script Info]\nScriptType: v4.00+\n"),
            "{ass}"
        );
        assert!(
            ass.ends_with(
                "Text\nDialogue: 1,0:00:01.23,0:00:02.00,Sign,Bob,10,20,30,fx,First\n\
                 Dialogue: 0,0:00:02.00,0:00:03.00,Default,,0,0,0,,Second, with comma\n"
            ),
            "{ass}"
        );
        assert_eq!(TrackText::new(Markup::Srt, None).ass(), None);
    }
}
