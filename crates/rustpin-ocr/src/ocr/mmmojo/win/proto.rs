//! MMMojo OCR v3/v4 极简 Protobuf 编解码实现。

use crate::{OcrLine, OcrResult, OcrWord};
use rustpin_core::PhysicalRect;

fn push_varint(buf: &mut Vec<u8>, mut val: u64) {
    loop {
        let byte = (val & 0x7F) as u8;
        val >>= 7;
        if val == 0 {
            buf.push(byte);
            break;
        }
        buf.push(byte | 0x80);
    }
}

fn push_tag(buf: &mut Vec<u8>, field: u32, wire_type: u8) {
    push_varint(buf, ((field as u64) << 3) | (wire_type as u64));
}

fn push_bytes_field(buf: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    push_tag(buf, field, 2);
    push_varint(buf, bytes.len() as u64);
    buf.extend_from_slice(bytes);
}

pub(super) fn encode_v4_request(task_id: u64, pic_path: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(pic_path.len() + 32);
    // field 1: task_id (uint64)
    push_tag(&mut out, 1, 0);
    push_varint(&mut out, task_id);
    // field 2: pic_path (string)
    push_bytes_field(&mut out, 2, pic_path.as_bytes());
    // field 6: rt = ReqType { t1: true, t2: true, t3: false }
    let mut rt = Vec::with_capacity(6);
    push_tag(&mut rt, 1, 0);
    push_varint(&mut rt, 1);
    push_tag(&mut rt, 2, 0);
    push_varint(&mut rt, 1);
    push_tag(&mut rt, 3, 0);
    push_varint(&mut rt, 0);
    push_bytes_field(&mut out, 6, &rt);
    out
}

pub(super) fn encode_v3_request(task_id: u64, pic_path: &str) -> Vec<u8> {
    let mut input = Vec::with_capacity(pic_path.len() + 8);
    push_bytes_field(&mut input, 1, pic_path.as_bytes());

    let mut out = Vec::with_capacity(input.len() + 16);
    // field 1: type = 0
    push_tag(&mut out, 1, 0);
    push_varint(&mut out, 0);
    // field 2: task_id
    push_tag(&mut out, 2, 0);
    push_varint(&mut out, task_id);
    // field 3: input
    push_bytes_field(&mut out, 3, &input);
    out
}

struct PbReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> PbReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_varint(&mut self) -> Option<u64> {
        let mut result = 0u64;
        let mut shift = 0u32;
        while self.pos < self.data.len() && shift < 64 {
            let b = self.data[self.pos];
            self.pos += 1;
            result |= ((b & 0x7F) as u64) << shift;
            if b & 0x80 == 0 {
                return Some(result);
            }
            shift += 7;
        }
        None
    }

    fn next_tag(&mut self) -> Option<(u32, u8)> {
        if self.pos >= self.data.len() {
            return None;
        }
        let key = self.read_varint()?;
        Some(((key >> 3) as u32, (key & 7) as u8))
    }

    fn read_bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.read_varint()? as usize;
        let end = self.pos.checked_add(len)?;
        if end > self.data.len() {
            return None;
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Some(slice)
    }

    fn read_f32(&mut self) -> Option<f32> {
        let end = self.pos.checked_add(4)?;
        if end > self.data.len() {
            return None;
        }
        let bytes: [u8; 4] = self.data[self.pos..end].try_into().ok()?;
        self.pos = end;
        Some(f32::from_le_bytes(bytes))
    }

    fn read_f64(&mut self) -> Option<f64> {
        let end = self.pos.checked_add(8)?;
        if end > self.data.len() {
            return None;
        }
        let bytes: [u8; 8] = self.data[self.pos..end].try_into().ok()?;
        self.pos = end;
        Some(f64::from_le_bytes(bytes))
    }

    fn skip(&mut self, wire_type: u8) -> Option<()> {
        match wire_type {
            0 => {
                self.read_varint()?;
                Some(())
            }
            1 => {
                self.pos = self.pos.checked_add(8)?;
                (self.pos <= self.data.len()).then_some(())
            }
            2 => {
                self.read_bytes()?;
                Some(())
            }
            5 => {
                self.pos = self.pos.checked_add(4)?;
                (self.pos <= self.data.len()).then_some(())
            }
            _ => None,
        }
    }
}

pub(super) fn decode_v4_handshake(data: &[u8]) -> bool {
    let mut r = PbReader::new(data);
    while let Some((field, wire)) = r.next_tag() {
        if field == 1 && wire == 0 {
            if let Some(v) = r.read_varint() {
                return v != 0;
            }
        } else if r.skip(wire).is_none() {
            break;
        }
    }
    false
}

fn peek_varint_field(data: &[u8], target_field: u32) -> Option<u64> {
    let mut r = PbReader::new(data);
    while let Some((field, wire)) = r.next_tag() {
        if field == target_field && wire == 0 {
            return r.read_varint();
        }
        r.skip(wire)?;
    }
    None
}

pub(super) fn peek_v4_task_id(data: &[u8]) -> Option<u64> {
    peek_varint_field(data, 1)
}

pub(super) fn peek_v3_task_id(data: &[u8]) -> Option<u64> {
    peek_varint_field(data, 2)
}

pub(super) fn decode_v4_response(
    data: &[u8],
    fallback_dims: (u32, u32),
) -> Option<(u64, Result<OcrResult, String>)> {
    let mut r = PbReader::new(data);
    let mut task_id: Option<u64> = None;
    let mut err_code: i32 = 0;
    let mut res_bytes: Option<&[u8]> = None;

    while let Some((field, wire)) = r.next_tag() {
        match (field, wire) {
            (1, 0) => task_id = r.read_varint(),
            (2, 0) => err_code = r.read_varint()? as i32,
            (3, 2) => res_bytes = r.read_bytes(),
            _ => r.skip(wire)?,
        }
    }

    let id = task_id?;
    if err_code != 0 {
        return Some((id, Err(format!("本地 OCR 引擎返回错误码 {err_code}"))));
    }
    let ocr = res_bytes
        .map(|b| decode_result_container(b, 3, 4, 5, fallback_dims))
        .unwrap_or_default();
    Some((id, Ok(ocr)))
}

pub(super) enum V3Message {
    Init(i32),
    Result(u64, Result<OcrResult, String>),
}

pub(super) fn decode_v3_response(data: &[u8], fallback_dims: (u32, u32)) -> Option<V3Message> {
    if data.is_empty() {
        return None;
    }
    let mut r = PbReader::new(data);
    // Proto3 中枚举/整数字段默认值 0 不会在线路中序列化，因此 msg_type 必须默认为 0（识别结果）。
    let mut msg_type: i32 = 0;
    let mut task_id: u64 = 0;
    let mut err_code: i32 = 0;
    let mut res_bytes: Option<&[u8]> = None;
    let mut parsed_any = false;

    while let Some((field, wire)) = r.next_tag() {
        parsed_any = true;
        match (field, wire) {
            (1, 0) => msg_type = r.read_varint()? as i32,
            (2, 0) => task_id = r.read_varint()?,
            (3, 0) => err_code = r.read_varint()? as i32,
            (4, 2) => res_bytes = r.read_bytes(),
            _ => r.skip(wire)?,
        }
    }

    if !parsed_any {
        return None;
    }

    match msg_type {
        1 => Some(V3Message::Init(err_code)),
        0 => {
            if err_code != 0 {
                Some(V3Message::Result(
                    task_id,
                    Err(format!("本地 OCR 引擎返回错误码 {err_code}")),
                ))
            } else {
                let ocr = res_bytes
                    .map(|b| decode_result_container(b, 1, 2, 3, fallback_dims))
                    .unwrap_or_default();
                Some(V3Message::Result(task_id, Ok(ocr)))
            }
        }
        _ => None,
    }
}

fn decode_result_container(
    data: &[u8],
    lines_field: u32,
    width_field: u32,
    height_field: u32,
    fallback_dims: (u32, u32),
) -> OcrResult {
    let mut r = PbReader::new(data);
    let mut raw_lines: Vec<&[u8]> = Vec::new();
    let mut img_width = 0u32;
    let mut img_height = 0u32;

    while let Some((field, wire)) = r.next_tag() {
        if field == lines_field && wire == 2 {
            if let Some(b) = r.read_bytes() {
                raw_lines.push(b);
            }
        } else if field == width_field && wire == 0 {
            if let Some(v) = r.read_varint() {
                img_width = v as u32;
            }
        } else if field == height_field && wire == 0 {
            if let Some(v) = r.read_varint() {
                img_height = v as u32;
            }
        } else if r.skip(wire).is_none() {
            break;
        }
    }

    // 微信 3.9 响应体中的宽高字段常为 0；此时回退为实际输入图像尺寸，确保 [0,1] 归一化坐标正确还原。
    if img_width <= 2 || img_height <= 2 {
        img_width = fallback_dims.0;
        img_height = fallback_dims.1;
    }

    let lines = raw_lines
        .into_iter()
        .filter_map(|b| decode_ocr_line(b, img_width, img_height))
        .collect();
    OcrResult { lines }
}

fn decode_ocr_line(data: &[u8], img_width: u32, img_height: u32) -> Option<OcrLine> {
    let mut r = PbReader::new(data);
    let mut text = String::new();
    let mut left = 0.0f32;
    let mut top = 0.0f32;
    let mut right = 0.0f32;
    let mut bottom = 0.0f32;
    let mut line_box: Option<(f32, f32, f32, f32)> = None;
    let mut words = Vec::new();

    while let Some((field, wire)) = r.next_tag() {
        match (field, wire) {
            (1, 2) => {
                if let Some(b) = r.read_bytes() {
                    line_box = decode_box(b);
                }
            }
            (2, 2) => {
                if let Some(b) = r.read_bytes() {
                    text = String::from_utf8_lossy(b).into_owned();
                }
            }
            (4, 2) => {
                if let Some(b) = r.read_bytes() {
                    if let Some(word) = decode_char_block(b, img_width, img_height) {
                        words.push(word);
                    }
                }
            }
            (5, 5) => left = r.read_f32()?,
            (5, 1) => left = r.read_f64()? as f32,
            (6, 5) => top = r.read_f32()?,
            (6, 1) => top = r.read_f64()? as f32,
            (7, 5) => right = r.read_f32()?,
            (7, 1) => right = r.read_f64()? as f32,
            (8, 5) => bottom = r.read_f32()?,
            (8, 1) => bottom = r.read_f64()? as f32,
            _ => r.skip(wire)?,
        }
    }

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (l, t, ri, b) = if right > left && bottom > top {
        (left, top, right, bottom)
    } else {
        line_box.unwrap_or((0.0, 0.0, 0.0, 0.0))
    };

    Some(OcrLine {
        text: trimmed.to_string(),
        bounds: float_box_to_rect(l, t, ri, b, img_width, img_height),
        words,
    })
}

fn decode_char_block(data: &[u8], img_width: u32, img_height: u32) -> Option<OcrWord> {
    let mut r = PbReader::new(data);
    let mut chars = String::new();
    let mut char_box: Option<(f32, f32, f32, f32)> = None;

    while let Some((field, wire)) = r.next_tag() {
        match (field, wire) {
            (1, 2) => {
                if let Some(b) = r.read_bytes() {
                    char_box = decode_box(b);
                }
            }
            (2, 2) => {
                if let Some(b) = r.read_bytes() {
                    chars = String::from_utf8_lossy(b).into_owned();
                }
            }
            _ => r.skip(wire)?,
        }
    }

    if chars.is_empty() {
        return None;
    }
    let (l, t, ri, b) = char_box?;
    Some(OcrWord {
        text: chars,
        bounds: float_box_to_rect(l, t, ri, b, img_width, img_height),
    })
}

fn decode_box(data: &[u8]) -> Option<(f32, f32, f32, f32)> {
    let mut r = PbReader::new(data);
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut count = 0u32;

    while let Some((field, wire)) = r.next_tag() {
        if (1..=4).contains(&field) && wire == 2 {
            if let Some(pb) = r.read_bytes() {
                if let Some((x, y)) = decode_point(pb) {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                    count += 1;
                }
            }
        } else if r.skip(wire).is_none() {
            break;
        }
    }

    (count > 0 && max_x >= min_x && max_y >= min_y).then_some((min_x, min_y, max_x, max_y))
}

fn decode_point(data: &[u8]) -> Option<(f32, f32)> {
    let mut r = PbReader::new(data);
    let mut x = 0.0f32;
    let mut y = 0.0f32;
    let mut got = false;
    while let Some((field, wire)) = r.next_tag() {
        match (field, wire) {
            (1, 5) => {
                x = r.read_f32()?;
                got = true;
            }
            (1, 1) => {
                x = r.read_f64()? as f32;
                got = true;
            }
            (2, 5) => {
                y = r.read_f32()?;
                got = true;
            }
            (2, 1) => {
                y = r.read_f64()? as f32;
                got = true;
            }
            _ => r.skip(wire)?,
        }
    }
    got.then_some((x, y))
}

fn float_box_to_rect(
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    img_width: u32,
    img_height: u32,
) -> PhysicalRect {
    if right <= left || bottom <= top {
        return PhysicalRect::new(0, 0, 0, 0);
    }
    // 兼容归一化 [0, 1] 与像素坐标两种返回形式
    let is_normalized = right <= 1.05 && bottom <= 1.05 && img_width > 2 && img_height > 2;
    let (sx, sy) = if is_normalized {
        (img_width as f32, img_height as f32)
    } else {
        (1.0, 1.0)
    };
    let x1 = (left * sx).round().max(0.0) as i32;
    let y1 = (top * sy).round().max(0.0) as i32;
    let x2 = (right * sx).round().max(x1 as f32) as i32;
    let y2 = (bottom * sy).round().max(y1 as f32) as i32;
    PhysicalRect::new(x1, y1, (x2 - x1).max(1) as u32, (y2 - y1).max(1) as u32)
}
