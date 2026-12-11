use crate::span::Span;
use std::fmt;

/// Pretty much self-explanatory, type of errors that we might encounter
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Lex,
    Parse,
    Compile,
    Runtime,
    Type,
    Name,
    Module,
    Limit,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceFrame {
    pub function: String,
    pub span: Option<Span>,
    pub source_name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct OrinError {
    pub kind: ErrorKind,
    pub message: String,
    pub span: Option<Span>,
    pub source_name: Option<String>,
    pub trace: Vec<TraceFrame>,
}

impl std::error::Error for OrinError {}
pub type OrinResult<T> = Result<T, OrinError>;

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            ErrorKind::Lex => "lex",
            ErrorKind::Parse => "parse",
            ErrorKind::Compile => "compile",
            ErrorKind::Runtime => "runtime",
            ErrorKind::Type => "type",
            ErrorKind::Name => "name",
            ErrorKind::Module => "module",
            ErrorKind::Limit => "limit",
        };
        f.write_str(label)
    }
}

impl OrinError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            span: None,
            source_name: None,
            trace: Vec::new(),
        }
    }
    pub fn at(kind: ErrorKind, message: impl Into<String>, span: Span) -> Self {
        Self {
            span: Some(span),
            ..Self::new(kind, message)
        }
    }
    pub fn with_source(mut self, source_name: impl Into<String>) -> Self {
        self.source_name = Some(source_name.into());
        self
    }
    pub fn push_frame(&mut self, function: impl Into<String>, span: Option<Span>) {
        self.trace.push(TraceFrame {
            function: function.into(),
            span,
            source_name: self.source_name.clone(),
        });
    }

    /// Render the error with a source snippet.
    ///
    /// This is deliberately separate from `Display`: an error owns a span,
    /// but it does not own the source text. The caller has the text
    pub fn render(&self, source: &str) -> String {
        let mut out = format!("{} error: {}", self.kind, self.message);
        if let Some(span) = self.span {
            let name = self.source_name.as_deref().unwrap_or("<input>");
            out.push_str(&format!("\n  --> {}:{}:{}", name, span.line, span.column));
            if let Some(line) = source.lines().nth((span.line as usize).saturating_sub(1)) {
                out.push_str(&format!("\n   |\n{:>4} | {}", span.line, line));
                let padded: String = line
                    .chars()
                    .take((span.column).saturating_sub(1) as usize)
                    .map(|c| if c == '\t' { '\t' } else { ' ' })
                    .collect();
                let width = span.end.saturating_sub(span.start).min(line.len()).max(1);
                out.push_str(&format!("\n   | {}^", padded));
                if width > 1 {
                    out.push_str(&"~".repeat(width - 1));
                }
            } else if span.start >= source.len() {
                out.push_str("\n   = note: reached the end of the file");
            }
        }
        for frame in self.trace.iter().rev() {
            let location = match (frame.source_name.as_deref(), frame.span) {
                (Some(name), Some(span)) => format!(" at {}:{}:{}", name, span.line, span.column),
                (Some(name), None) => format!(" at {name}"),
                (None, Some(span)) => format!(" at {}:{}", span.line, span.column),
                (None, None) => String::new(),
            };
            out.push_str(&format!("\n  in {}{}", frame.function, location));
        }
        out
    }
}

impl fmt::Display for OrinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} error: {}", self.kind, self.message)?;
        if let Some(span) = self.span {
            write!(f, " (line {}, column {})", span.line, span.column)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_aligns_the_caret_block() {
        let error = OrinError::at(ErrorKind::Runtime, "boom", Span::new(4, 8, 1, 5))
            .with_source("test.orin");
        let text = error.render("var x = 1;");
        assert!(text.contains("  --> test.orin:1:5"));
        assert!(text.contains("   |"));
        assert!(text.contains("   |     ^~~~"));
    }
}
