// Retain only the field prefix so a fragmented event never requires buffering its payload.
#[derive(Default)]
pub struct Events {
    prefix: usize,
    in_event: bool,
}

impl Events {
    pub fn boundary(&self) -> bool {
        !self.in_event && self.prefix == 0
    }

    pub fn observe(&mut self, bytes: &[u8]) -> bool {
        const DATA: &[u8] = b"data:";
        let mut progress = false;
        for byte in bytes {
            match byte {
                b'\n' => {
                    self.in_event = self.prefix != 0;
                    self.prefix = 0;
                }
                b'\r' => {
                    // A timeout error cannot safely split a CRLF pair.
                    self.in_event = true;
                }
                _ if DATA.get(self.prefix) == Some(byte) => {
                    self.prefix += 1;
                    progress |= self.prefix == DATA.len();
                }
                _ => self.prefix = DATA.len() + 1,
            }
        }
        progress
    }
}

#[test]
fn fragmented_fields_and_comments() {
    let mut events = Events::default();
    assert!(!events.observe(b": ping\r\n\r\nda"));
    assert!(!events.boundary());
    assert!(events.observe(b"ta: ok\r\n\r"));
    assert!(!events.boundary());
    assert!(!events.observe(b"\n"));
    assert!(events.boundary());
}

// Router 2.4 timestamps the first body bytes. Discard only leading blank lines
// and comments, even when the transport splits them across several frames.
#[derive(Default)]
pub struct Preamble {
    comment: bool,
    started: bool,
}

impl Preamble {
    pub fn skip(&mut self, bytes: &[u8]) -> usize {
        if self.started {
            return 0;
        }
        for (index, byte) in bytes.iter().enumerate() {
            match byte {
                b'\n' | b'\r' => self.comment = false,
                b':' => self.comment = true,
                _ if self.comment => {}
                _ => {
                    self.started = true;
                    return index;
                }
            }
        }
        bytes.len()
    }
}

#[test]
fn comments_do_not_start_the_token_clock() {
    let mut state = Preamble::default();
    assert_eq!(state.skip(b": pi"), 4);
    assert_eq!(state.skip(b"ng\r\n\r\ndata: x"), 6);
    assert_eq!(state.skip(b": next"), 0);
}

// Match only an entire SSE data field, without retaining model output.
#[derive(Default)]
pub struct Done {
    offset: usize,
    pub seen: bool,
}
impl Done {
    pub fn observe(&mut self, data: &[u8]) {
        const MARKER: &[u8] = b"data:[DONE]";
        for &byte in data {
            if matches!(byte, b'\n' | b'\r') {
                self.seen |= self.offset == MARKER.len();
                self.offset = 0;
            } else if !(matches!(byte, b' ' | b'\t')
                && (self.offset == 5 || self.offset == MARKER.len()))
            {
                self.offset = if MARKER.get(self.offset) == Some(&byte) {
                    self.offset + 1
                } else {
                    MARKER.len() + 1
                };
            }
        }
    }
}

#[test]
fn done_marker_must_be_a_complete_field() {
    let mut state = Done::default();
    state.observe(b"data: \"[DONE]\"\n\ndata: [DONE]x\n\n: data:[DONE]\n");
    assert!(!state.seen);
    state.observe(b"data: [DO");
    state.observe(b"NE]\r\n");
    assert!(state.seen);
}
