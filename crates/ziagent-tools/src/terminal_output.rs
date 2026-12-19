//! Terminal 日志摘要；保留继承的首尾/错误上下文算法，不再持有独立执行器。
use crate::process::OutputLine;
use crate::{Excerpt, MAX_LINE_CHARS, OutputLimit, Source, Spill, shell_path};
use std::{
    borrow::Cow,
    collections::VecDeque,
    fs::File,
    io::{BufRead, Write as _},
    ops::Range,
    path::{Path, PathBuf},
};
use ziagent_core::tool::{KeptEnd, OutputCut};

pub(crate) fn summarize(log: &Path) -> std::io::Result<(String, Option<OutputCut>)> {
    let mut kept = Kept {
        cut: Some(OutputLimit::default()),
        spill: Some(Spill(log.parent().unwrap_or(Path::new(".")).into())),
        local: true,
        ..Default::default()
    };
    for line in std::io::BufReader::new(File::open(log)?).lines() {
        let value: serde_json::Value = serde_json::from_str(&line?)?;
        if let Some(text) = value["text"].as_str() {
            for part in text.split_inclusive('\n') {
                let piece = if value["stream"] == "stderr" {
                    OutputLine::Err(part.into())
                } else {
                    OutputLine::Out(part.into())
                };
                kept.push(&piece);
            }
        }
    }
    Ok(kept.text())
}

// Compatibility projection for terminal results saved before structured Job output.
pub fn split_status(text: &str) -> (&str, Option<&str>) {
    let at = text.rfind('\n').map_or(0, |at| at + 1);
    let (body, last) = text.split_at(at);
    if last.ends_with(']')
        && ["[exit code ", "[killed by ", "[timed out after "]
            .iter()
            .any(|p| last.starts_with(p))
    {
        (body, Some(last))
    } else {
        (text, None)
    }
}

const MAX_HELD: usize = 1024 * 1024;

const CONTEXT: usize = 3;

const MAX_PICKED: usize = 300;

const FAILURES: [&str; 8] = [
    "FAILED",
    "FAIL:",
    "failed",
    "panicked",
    "Traceback",
    "Error:",
    "error:",
    "fatal:",
];

fn matters(line: &str) -> Option<Failure> {
    let start = line.len() - line.trim_start().len();
    let rest = line.get(start..).unwrap_or_default();
    if let Some(word) = ["error", "Error"]
        .into_iter()
        .find(|word| rest.starts_with(word))
    {
        return Some(Failure {
            word,
            span: start..start + word.len(),
        });
    }
    FAILURES
        .into_iter()
        .filter_map(|word| {
            let at = line.find(word)?;
            Some(Failure {
                word,
                span: at..at + word.len(),
            })
        })
        .min_by_key(|failure| failure.span.start)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Failure {
    word: &'static str,
    span: Range<usize>,
}

fn plain(line: &str) -> Cow<'_, str> {
    if !line.contains('\x1b') {
        return Cow::Borrowed(line);
    }
    let mut text = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            text.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                let _ = chars.by_ref().find(|c| ('\x40'..='\x7e').contains(c));
            }

            Some(']' | 'P' | 'X' | '^' | '_') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }

            Some(' '..='/') => {
                let _ = chars.by_ref().find(|c| !(' '..='/').contains(c));
            }
            _ => {}
        }
    }
    Cow::Owned(text)
}

struct Line {
    at: usize,

    body: String,

    mark: String,

    bytes: usize,

    matters: Option<Failure>,
}

impl Line {
    fn text(&self) -> String {
        format!("{}{}\n", self.body, self.mark)
    }

    fn len(&self) -> usize {
        self.body.len() + self.mark.len() + 1
    }

    fn long(&self) -> bool {
        !self.mark.is_empty()
    }

    fn shorten(&mut self, chars: usize, spill: Option<&str>) {
        let span = self.matters.as_ref().map(|failure| failure.span.clone());
        let cut = Excerpt::within(&self.body, self.bytes, span, chars);
        if !cut.is_cut() {
            return;
        }
        let what = match &self.matters {
            Some(failure) => format!("`{}`", failure.word),
            None => String::new(),
        };
        let source = spill.map(|path| Source {
            path,
            line: self.at + 1,
        });
        let (kept, mark) = (cut.kept().len(), cut.mark(&what, source));
        self.body.truncate(kept);
        self.mark = mark;
    }
}

#[derive(Default)]
struct Kept {
    cut: Option<OutputLimit>,

    held: [String; 2],

    lines: usize,

    head: Vec<Line>,

    head_bytes: usize,

    picked: Vec<Line>,

    picked_bytes: usize,

    later: VecDeque<Line>,

    later_bytes: usize,

    missed: bool,

    context: usize,

    tail: VecDeque<Line>,

    tail_bytes: usize,

    cutting: bool,

    spill: Option<Spill>,

    spilled: Option<(PathBuf, File)>,

    unspilled: Option<String>,

    local: bool,
}

impl Kept {
    fn push(&mut self, piece: &OutputLine) {
        let held = match piece {
            OutputLine::Out(_) => 0,
            OutputLine::Err(_) => 1,
        };
        let Some(line) = self.held.get_mut(held) else {
            return;
        };
        line.push_str(&piece.text());
        if line.ends_with('\n') || line.len() >= MAX_HELD {
            let line = std::mem::take(line);
            self.line(line);
        }
    }

    fn flush(&mut self) {
        for held in 0..self.held.len() {
            if let Some(line) = self.held.get_mut(held).map(std::mem::take)
                && !line.is_empty()
            {
                self.line(line);
            }
        }
    }

    fn line(&mut self, line: String) {
        let line = plain(&line);
        let mut line = line.into_owned();
        if line.is_empty() {
            return;
        }
        if !line.ends_with('\n') {
            line.push('\n');
        }
        if let Some((path, file)) = &mut self.spilled
            && let Err(error) = file.write_all(line.as_bytes())
        {
            self.unspilled = Some(format!("writing {} failed: {error}", path.display()));
            self.spilled = None;
        }
        let body = line.strip_suffix('\n').unwrap_or(&line);
        let mut line = Line {
            at: self.lines,
            matters: self.cut.and_then(|_| matters(body)),
            bytes: body.trim_end_matches('\r').len(),
            body: body.to_owned(),
            mark: String::new(),
        };
        let spill = self.spill_path();
        if self.cutting {
            line.shorten(MAX_LINE_CHARS, spill.as_deref());
        }
        self.tail_bytes += line.len();
        self.tail.push_back(line);
        self.lines += 1;
        let Some(limit) = self.cut else {
            return;
        };
        if !self.cutting {
            if self.tail.len() <= limit.lines && self.tail_bytes <= limit.bytes {
                return;
            }
            self.cutting = true;
            self.spill();
            let spill = self.spill_path();
            for line in &mut self.tail {
                line.shorten(MAX_LINE_CHARS, spill.as_deref());
            }
            self.tail_bytes = self.tail.iter().map(Line::len).sum();
            while self.head.len() < limit.lines / 2
                && let Some(line) = self.tail.pop_front()
            {
                if self.head_bytes + line.len() > limit.bytes / 2 {
                    self.tail.push_front(line);
                    break;
                }
                self.head_bytes += line.len();
                self.tail_bytes -= line.len();
                self.head.push(line);
            }
        }

        let spill = self.spill_path();
        while self.tail.len()
            > limit
                .lines
                .saturating_sub(self.head.len() + self.picked.len() + self.later.len())
            || self.tail_bytes
                > limit
                    .bytes
                    .saturating_sub(self.head_bytes + self.picked_bytes + self.later_bytes)
        {
            let Some(mut line) = self.tail.pop_front() else {
                break;
            };
            self.tail_bytes -= line.len();
            if line.matters.is_some() {
                self.context = CONTEXT + 1;
            }
            if self.context > 0 {
                self.context -= 1;
                line.shorten(MAX_PICKED, spill.as_deref());
                self.pick(limit, line);
            }
        }
    }

    fn pick(&mut self, limit: OutputLimit, line: Line) {
        let (lines, bytes) = (limit.lines / 8, limit.bytes / 8);
        if self.later.is_empty()
            && self.picked.len() < lines
            && self.picked_bytes + line.len() <= bytes
        {
            self.picked_bytes += line.len();
            self.picked.push(line);
            return;
        }
        self.later_bytes += line.len();
        self.later.push_back(line);
        while self.later.len() > lines || self.later_bytes > bytes {
            self.missed = true;
            while let Some(line) = self.later.pop_front() {
                self.later_bytes -= line.len();
                if self.later.front().is_none_or(|line| line.matters.is_some()) {
                    break;
                }
            }
        }
    }

    fn spill(&mut self) {
        let Some(spill) = self.spill.take() else {
            return;
        };
        let spilled = spill.create("bash").and_then(|(path, mut file)| {
            (self.tail.iter())
                .try_for_each(|line| file.write_all(line.text().as_bytes()))
                .map(|()| (path, file))
        });
        match spilled {
            Ok(spilled) => self.spilled = Some(spilled),
            Err(error) => self.unspilled = Some(format!("making its file failed: {error}")),
        }
    }

    fn spill_path(&self) -> Option<String> {
        let (path, _) = self.spilled.as_ref().filter(|_| self.local)?;
        shell_path(&path.to_string_lossy())
    }

    fn text(mut self) -> (String, Option<OutputCut>) {
        self.flush();
        let kept_lines = self.head.len() + self.picked.len() + self.later.len() + self.tail.len();
        let errors = match self.missed {
            true => "the first and last lines with errors or failures",
            false => "lines with errors or failures",
        };
        let cut = self.lines - kept_lines;
        let kept: Vec<&Line> = (self.head.iter().chain(&self.picked))
            .chain(&self.later)
            .chain(&self.tail)
            .collect();
        let long: Vec<usize> = kept
            .iter()
            .filter(|line| line.long())
            .map(|line| line.at)
            .collect();
        let mut text = String::new();
        let mut fact = None;
        if cut > 0 || !long.is_empty() {
            let mut what = Vec::new();
            if cut > 0 {
                what.push(format!(
                    "{cut} of {} lines cut, but for {errors}",
                    self.lines
                ));
            }
            if !long.is_empty() {
                what.push(format!(
                    "{} long {} cut short",
                    long.len(),
                    if long.len() == 1 { "line" } else { "lines" }
                ));
            }
            let what = what.join(", and ");
            match &self.spilled {
                Some((path, _)) => {
                    let mut next = 0;
                    let (first, gap) = kept
                        .iter()
                        .find_map(|line| {
                            let gap = (line.at > next).then(|| (next + 1, line.at - next));
                            next = line.at + 1;
                            gap
                        })
                        .unwrap_or((next + 1, cut));
                    let read = match long.first() {
                        Some(at) if cut == 0 => format!(
                            "with offset {} and limit 1 for the first long line, whose note says \
                             how to read on in it",
                            at + 1
                        ),
                        _ => format!(
                            "with offset {first} and limit {} for the first lines cut",
                            gap.min(crate::MAX_LINES)
                        ),
                    };
                    text.push_str(&format!(
                        "[{what}; all of the output is in {}: `read` it there {read}, rather \
                         than running the command again; if this result was also spilled to a \
                         blob: artifact, the blob is the canonical full copy]\n",
                        path.display(),
                    ));
                }
                None => match &self.unspilled {
                    Some(why) => text.push_str(&format!(
                        "[{what}; the whole output could not be kept, as {why}]\n"
                    )),
                    None => text.push_str(&format!("[{what}]\n")),
                },
            }
            fact = Some(OutputCut {
                kept: KeptEnd::Ends,
                kept_lines,
                total_lines: self.lines,
                spill: self
                    .spilled
                    .as_ref()
                    .map(|(path, _)| path.to_string_lossy().into_owned()),
            });
        }
        let mut next = 0;
        for line in kept {
            if line.at > next {
                text.push_str(&format!(
                    "[… {} lines cut (lines {}-{}) …]\n",
                    line.at - next,
                    next + 1,
                    line.at
                ));
            }
            text.push_str(&line.text());
            next = line.at + 1;
        }
        (text, fact)
    }
}
