//! Source locations.
//! <------------------------------------------------------------>
//! A `Span` answers "where in the source did this come from?".
//! Byte offsets are for slicing the original `&str`; line and column are
//! for humans (both 1-based).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    /// First byte of the construct
    pub start: usize,
    /// One past the last byte of the construct
    pub end: usize,
    /// 1-based line of `start`
    pub line: u32,
    /// 1-based column of `start`, counted in characters (btw not in bytes, it's dumb no?)
    pub column: u32,
}

impl Span {
    pub const fn new(start: usize, end: usize, line: u32, column: u32) -> Self {
        Self {
            start,
            end,
            line,
            column,
        }
    }

    /// A span that covers both `self` and `other`. Used for binary
    /// expressions: `3 + 2` has the span from `3` through `2
    pub fn merge(self, other: Span) -> Span {
        if self.start == 0 && self.end == 0 {
            return other;
        }
        if other.start == 0 && other.end == 0 {
            return self;
        }
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
            line: if self.start <= other.start {
                self.line
            } else {
                other.line
            },
            column: if self.start <= other.start {
                self.column
            } else {
                other.column
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_the_earlier_start_and_column() {
        let early = Span::new(1, 2, 1, 2);
        let late = Span::new(5, 6, 1, 6);
        let merged = early.merge(late);
        assert_eq!((merged.start, merged.end), (1, 6));
        assert_eq!((merged.line, merged.column), (1, 2));

        let reversed = late.merge(early);
        assert_eq!((reversed.start, reversed.end), (1, 6));
        assert_eq!((reversed.line, reversed.column), (1, 2));
    }
}
