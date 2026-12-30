//! Server-sent events, as far as they are needed: only what they carry.

use std::collections::VecDeque;

#[derive(Default)]
pub struct Events {
    /// The line that is not complete yet.
    line: Vec<u8>,
    data: Option<String>,
    ready: VecDeque<String>,
    /// All that was no event, for servers that answer with something else.
    other: Vec<u8>,
}

impl Events {
    pub fn add(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                self.end_line();
            } else {
                self.line.push(b);
            }
        }
    }

    fn end_line(&mut self) {
        let mut line = std::mem::take(&mut self.line);
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.is_empty() {
            self.ready.extend(self.data.take());
        } else if let Some(d) = line.strip_prefix(b"data:") {
            let d = String::from_utf8_lossy(d.strip_prefix(b" ").unwrap_or(d));
            match &mut self.data {
                Some(all) => {
                    all.push('\n');
                    all.push_str(&d);
                }
                None => self.data = Some(d.into_owned()),
            }
        } else if self.other.len() < 64 << 10 && !line.starts_with(b"event:") {
            self.other.extend_from_slice(&line);
            self.other.push(b'\n');
        }
    }

    pub fn next(&mut self) -> Option<String> {
        self.ready.pop_front()
    }

    pub fn rest(&mut self) -> Vec<u8> {
        self.end_line();
        std::mem::take(&mut self.other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_put_together_from_any_pieces() {
        let text =
            "event: a\r\ndata: {\"x\":\r\ndata: \"é\"}\r\n\r\n: ping\n\ndata:two\n\ndata: cut";
        let mut e = Events::default();
        let mut got = Vec::new();
        for b in text.as_bytes() {
            e.add(&[*b]);
            got.extend(e.next());
        }
        assert_eq!(got, ["{\"x\":\n\"é\"}", "two"]);
        assert_eq!(e.rest(), b": ping\n");
    }
}
