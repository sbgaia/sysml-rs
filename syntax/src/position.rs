//! Lines and columns of byte offsets, computed from the source when asked for.

/// A place in a source, both numbers from one.
///
/// The column counts Unicode scalar values. A tab counts as one and a byte
/// order mark at the start of the source as none. A line ends with CRLF, LF
/// or a lone CR, which still belongs to the line that it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub line: usize,
    pub column: usize,
}

/// The position of each byte offset, in the order given. One walk over the
/// source answers all of them. An offset past the end stands for the end.
pub fn positions(source: &[u8], offsets: &[usize]) -> Vec<Position> {
    let mut here = Position { line: 1, column: 1 };
    let mut found = vec![here; offsets.len()];
    let mut order: Vec<_> = (0..offsets.len()).collect();
    order.sort_unstable_by_key(|&i| offsets[i]);
    let start = if source.starts_with(b"\xef\xbb\xbf") {
        3
    } else {
        0
    };
    let mut rest = source.iter().enumerate().skip(start).peekable();
    for i in order {
        while let Some((_, &byte)) = rest.next_if(|(at, _)| *at < offsets[i]) {
            let pair = byte == b'\r' && rest.peek().is_some_and(|(_, &next)| next == b'\n');
            if byte == b'\n' || (byte == b'\r' && !pair) {
                here.line += 1;
                here.column = 1;
            } else if byte & 0xc0 != 0x80 {
                // Only the first byte of a character advances the column.
                here.column += 1;
            }
        }
        found[i] = here;
    }
    found
}
