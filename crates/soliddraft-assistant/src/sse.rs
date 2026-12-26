//! A server-sent events reader: bytes in as they arrive, `(event, data)` pairs out.
//!
//! Follows the WHATWG event-stream rules the services need: `event:` and `data:`
//! fields, multi-line data joined with `\n`, comments starting with `:`, a blank line
//! ending the event, and `\n`, `\r\n` or `\r` line ends. Bytes can be cut anywhere.

/// One event from the stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    /// The `event:` field, or `message` when absent.
    pub event: String,
    /// The `data:` lines joined with `\n`.
    pub data: String,
}

/// Reads events from bytes as they arrive.
#[derive(Debug, Default)]
pub struct SseReader {
    line: Vec<u8>,
    after_return: bool,
    event: String,
    data: Option<String>,
}

impl SseReader {
    /// Adds bytes and returns every event they complete.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        let mut out = Vec::new();
        for &b in bytes {
            if std::mem::take(&mut self.after_return) && b == b'\n' {
                continue;
            }
            self.after_return = b == b'\r';
            if matches!(b, b'\n' | b'\r') {
                out.extend(self.end_line());
            } else {
                self.line.push(b);
            }
        }
        out
    }

    /// The event a stream that ended without a blank line leaves behind.
    pub fn end(&mut self) -> Option<SseEvent> {
        self.end_line().or_else(|| self.end_line())
    }

    fn end_line(&mut self) -> Option<SseEvent> {
        let line = std::mem::take(&mut self.line);
        let line = String::from_utf8_lossy(&line);
        if line.is_empty() {
            let event = std::mem::take(&mut self.event);
            let data = self.data.take()?;
            return Some(SseEvent { event: if event.is_empty() { "message".into() } else { event }, data });
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (&*line, ""),
        };
        match field {
            "event" => self.event = value.to_owned(),
            "data" => match &mut self.data {
                Some(d) => {
                    d.push('\n');
                    d.push_str(value);
                }
                None => self.data = Some(value.to_owned()),
            },
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_read_the_same_however_the_bytes_are_cut() {
        let text = "event: ping\ndata: {\"type\":\"ping\"}\n\n: comment\r\nevent: a\r\ndata: x\r\ndata: \u{e9}\r\n\r\ndata: last";
        let event = |event: &str, data: &str| SseEvent { event: event.into(), data: data.into() };
        let expected = [event("ping", "{\"type\":\"ping\"}"), event("a", "x\n\u{e9}"), event("message", "last")];
        for size in 1..=text.len() {
            let mut reader = SseReader::default();
            let mut events: Vec<SseEvent> = text.as_bytes().chunks(size).flat_map(|c| reader.push(c)).collect();
            events.extend(reader.end());
            assert_eq!(events, expected, "in pieces of {size}");
        }
    }
}
