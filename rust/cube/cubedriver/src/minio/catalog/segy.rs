//! SEG-Y (rev 0/1/2) header reader: textual header, binary header and the
//! first trace header are enough for rate, samples, traces and start time.

use chrono::{Duration, NaiveDate, TimeZone, Utc};
use serde_json::json;

use super::{Header, Ranged};
use crate::error::{DriverError, Result};

const TEXT_LEN: usize = 3200;
const BIN_END: usize = 3600;
const TRACE_HDR: u64 = 240;
const READ_LEN: u64 = 3840;

fn err(msg: impl Into<String>) -> DriverError {
    DriverError::Query(msg.into())
}

/// Bytes per sample from the SEG-Y rev 2 format code.
fn bytes_per_sample(code: u16) -> Option<u64> {
    match code {
        1 | 2 | 4 | 5 | 10 => Some(4),
        3 | 11 => Some(2),
        6 | 9 | 12 => Some(8),
        7 | 15 => Some(3),
        8 | 16 => Some(1),
        _ => None,
    }
}

/// cp037 (EBCDIC) to ASCII for printable characters; unknown bytes are spaces.
fn ebcdic(b: u8) -> char {
    match b {
        0x4B => '.',
        0x4C => '<',
        0x4D => '(',
        0x4E => '+',
        0x4F => '|',
        0x50 => '&',
        0x5A => '!',
        0x5B => '$',
        0x5C => '*',
        0x5D => ')',
        0x5E => ';',
        0x60 => '-',
        0x61 => '/',
        0x6B => ',',
        0x6C => '%',
        0x6D => '_',
        0x6E => '>',
        0x6F => '?',
        0x79 => '`',
        0x7A => ':',
        0x7B => '#',
        0x7C => '@',
        0x7D => '\'',
        0x7E => '=',
        0x7F => '"',
        0x81..=0x89 => (b'a' + (b - 0x81)) as char,
        0x91..=0x99 => (b'j' + (b - 0x91)) as char,
        0xA1 => '~',
        0xA2..=0xA9 => (b's' + (b - 0xA2)) as char,
        0xB0 => '^',
        0xBA => '[',
        0xBB => ']',
        0xC0 => '{',
        0xC1..=0xC9 => (b'A' + (b - 0xC1)) as char,
        0xD0 => '}',
        0xD1..=0xD9 => (b'J' + (b - 0xD1)) as char,
        0xE0 => '\\',
        0xE2..=0xE9 => (b'S' + (b - 0xE2)) as char,
        0xF0..=0xF9 => (b'0' + (b - 0xF0)) as char,
        _ => ' ',
    }
}

/// The 3200 bytes as 80-column lines, trimmed. Byte 0 = 0xC3 is an EBCDIC 'C'.
fn textual_header(raw: &[u8]) -> String {
    let is_ebcdic = raw[0] == 0xC3;
    let text: Vec<char> = raw
        .iter()
        .map(|&b| {
            if is_ebcdic {
                ebcdic(b)
            } else if (0x20..0x7F).contains(&b) {
                b as char
            } else {
                ' '
            }
        })
        .collect();
    text.chunks(80)
        .map(|l| l.iter().collect::<String>().trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string()
}

pub async fn read_header(r: &dyn Ranged) -> Result<Header> {
    let size = r.size();
    let buf = r.read(0, READ_LEN.min(size)).await?;
    if buf.len() < BIN_END {
        return Err(err(format!(
            "SEG-Y file too short: {} bytes, the textual and binary headers need {BIN_END}",
            buf.len()
        )));
    }

    let u16_be = |o: usize| u16::from_be_bytes([buf[o], buf[o + 1]]);
    let u16_le = |o: usize| u16::from_le_bytes([buf[o], buf[o + 1]]);
    // Big endian unless only the little-endian reading of the format code is valid.
    let valid = |c: u16| (1..=16).contains(&c);
    let big = valid(u16_be(3224)) || !valid(u16_le(3224));
    let u16_at = |o: usize| if big { u16_be(o) } else { u16_le(o) };

    let interval = u16_at(3216);
    let samples = u16_at(3220);
    let format = u16_at(3224);
    let revision = u16_at(3500);
    let ext_raw = u16_at(3504) as i16;
    let ext = ext_raw.max(0) as u64;

    let bps = bytes_per_sample(format)
        .ok_or_else(|| err(format!("unknown SEG-Y format code {format}")))?;
    if interval == 0 || samples == 0 {
        return Err(err(
            "SEG-Y binary header has a zero sample interval or sample count",
        ));
    }
    let data_start = BIN_END as u64 + ext * TEXT_LEN as u64;
    let trace_len = TRACE_HDR + samples as u64 * bps;
    let traces = size.saturating_sub(data_start) / trace_len;

    let duration_s = samples as f64 * interval as f64 / 1e6;
    // Time fields of the first trace header (year, day of year, h, m, s).
    // Extended textual headers push the first trace header past the initial read.
    let th = if ext == 0 {
        buf[BIN_END..].to_vec()
    } else {
        r.read(data_start, TRACE_HDR).await?
    };
    let start_time = if th.len() >= 166 {
        let at = |o: usize| {
            if big {
                u16::from_be_bytes([th[o], th[o + 1]])
            } else {
                u16::from_le_bytes([th[o], th[o + 1]])
            }
        };
        let year = at(156) as i32;
        let (day, h, m, s) = (at(158), at(160), at(162), at(164));
        if year == 0 {
            None
        } else {
            NaiveDate::from_yo_opt(year, day as u32)
                .and_then(|d| d.and_hms_opt(h as u32, m as u32, s as u32))
                .map(|t| Utc.from_utc_datetime(&t))
        }
    } else {
        None
    };
    let end_time = start_time
        .and_then(|t| t.checked_add_signed(Duration::microseconds((duration_s * 1e6).round() as i64)));

    Ok(Header {
        start_time,
        end_time,
        duration_s: Some(duration_s),
        sample_rate_hz: Some(1e6 / interval as f64),
        samples_per_trace: Some(samples as i64),
        channel_count: Some(traces as i64),
        json: Some(json!({
            "textual_header": textual_header(&buf[..TEXT_LEN]),
            "binary": {
                "interval_us": interval,
                "samples_per_trace": samples,
                "format_code": format,
                "revision": revision,
                "byte_order": if big { "big" } else { "little" },
                "extended_headers": ext_raw,
            }
        })),
        ..Header::default()
    })
}
