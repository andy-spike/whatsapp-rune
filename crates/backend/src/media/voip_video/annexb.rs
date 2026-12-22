pub const AUD_NAL: [u8; 6] = [0, 0, 0, 1, 9, 0xf0];

const NAL_TYPE_IDR: u8 = 5;
const NAL_TYPE_AUD: u8 = 9;

fn find_start_code(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    if bytes.len() < 3 || from >= bytes.len() {
        return None;
    }
    let mut index = from;
    while index + 2 < bytes.len() {
        if bytes[index] == 0 && bytes[index + 1] == 0 && bytes[index + 2] == 1 {
            if index > 0 && bytes[index - 1] == 0 {
                return Some((index - 1, 4));
            }
            return Some((index, 3));
        }
        index += 1;
    }
    None
}

fn trim_trailing_zeros(bytes: &[u8], from: usize) -> usize {
    let mut end = bytes.len();
    while end > from && bytes[end - 1] == 0 {
        end -= 1;
    }
    end
}

fn nal_type_of(payload: &[u8]) -> Option<u8> {
    payload.first().map(|byte| byte & 0x1f)
}

fn retained_trailing_zeros(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .rev()
        .take_while(|byte| **byte == 0)
        .take(3)
        .count()
}

#[derive(Default)]
pub struct AuSplitter {
    raw: Vec<u8>,
    current_au: Vec<u8>,
}

impl AuSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<Vec<u8>> {
        self.raw.extend_from_slice(chunk);
        let mut emitted = Vec::new();
        loop {
            if self.raw.is_empty() {
                break;
            }
            let starts_with_code = self.raw.starts_with(&[0, 0, 1])
                || self.raw.starts_with(&[0, 0, 0, 1]);
            if !starts_with_code {
                let Some((start, _)) = find_start_code(&self.raw, 0) else {
                    let keep = retained_trailing_zeros(&self.raw);
                    let drop_len = self.raw.len() - keep;
                    self.raw.drain(..drop_len);
                    break;
                };
                self.raw.drain(..start);
                continue;
            }
            let code_len = if self.raw.starts_with(&[0, 0, 0, 1]) {
                4
            } else {
                3
            };
            let Some((next_start, _)) = find_start_code(&self.raw, code_len) else {
                break;
            };
            if next_start < code_len {
                break;
            }
            let nal = self.raw[..next_start].to_vec();
            self.raw.drain(..next_start);
            self.process_nal(&nal, code_len, &mut emitted);
        }
        emitted
    }

    pub fn flush(&mut self) -> Vec<Vec<u8>> {
        let mut emitted = Vec::new();
        if !self.raw.is_empty() {
            let code_len = if self.raw.starts_with(&[0, 0, 0, 1]) {
                Some(4)
            } else if self.raw.starts_with(&[0, 0, 1]) {
                Some(3)
            } else {
                None
            };
            if let Some(code_len) = code_len {
                let nal = std::mem::take(&mut self.raw);
                self.process_nal(&nal, code_len, &mut emitted);
            } else {
                self.raw.clear();
            }
        }
        if !self.current_au.is_empty() {
            emitted.push(std::mem::take(&mut self.current_au));
        }
        emitted
    }

    fn process_nal(&mut self, nal: &[u8], code_len: usize, emitted: &mut Vec<Vec<u8>>) {
        let end = trim_trailing_zeros(nal, code_len);
        if end <= code_len {
            return;
        }
        let payload = &nal[code_len..end];
        let Some(nal_type) = nal_type_of(payload) else {
            return;
        };
        if nal_type == NAL_TYPE_AUD {
            if !self.current_au.is_empty() {
                emitted.push(std::mem::take(&mut self.current_au));
            }
            return;
        }
        self.current_au.extend_from_slice(&[0, 0, 0, 1]);
        self.current_au.extend_from_slice(payload);
    }

    pub fn pending_bytes(&self) -> usize {
        self.raw.len() + self.current_au.len()
    }
}

pub fn split_access_units(data: &[u8]) -> Vec<Vec<u8>> {
    let mut splitter = AuSplitter::new();
    let mut units = splitter.push(data);
    units.extend(splitter.flush());
    units
}

pub fn au_has_idr(au: &[u8]) -> bool {
    let mut index = 0;
    while let Some((start, code_len)) = find_start_code(au, index) {
        let payload_start = start + code_len;
        if payload_start >= au.len() {
            break;
        }
        if let Some(nal_type) = nal_type_of(&au[payload_start..])
            && nal_type == NAL_TYPE_IDR
        {
            return true;
        }
        index = payload_start;
    }
    false
}

pub fn au_carries_parameter_or_idr(au: &[u8]) -> bool {
    let mut index = 0;
    while let Some((start, code_len)) = find_start_code(au, index) {
        let payload_start = start + code_len;
        if payload_start >= au.len() {
            break;
        }
        if let Some(nal_type) = nal_type_of(&au[payload_start..])
            && matches!(nal_type, NAL_TYPE_IDR | 7 | 8)
        {
            return true;
        }
        index = payload_start;
    }
    false
}

pub fn au_contains_aud(au: &[u8]) -> bool {
    let mut index = 0;
    while let Some((start, code_len)) = find_start_code(au, index) {
        let payload_start = start + code_len;
        if payload_start >= au.len() {
            break;
        }
        if let Some(nal_type) = nal_type_of(&au[payload_start..])
            && nal_type == NAL_TYPE_AUD
        {
            return true;
        }
        index = payload_start;
    }
    false
}
