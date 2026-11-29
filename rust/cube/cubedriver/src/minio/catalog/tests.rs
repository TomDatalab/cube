use chrono::{TimeZone, Utc};

use super::*;

/// Builds a SEG-Y file with zeroed samples. The first trace header carries
/// 2024-04-09 (day 100) 12:34:56. Reused by the folder builder tests.
pub(super) fn segy(
    big_endian: bool,
    interval_us: u16,
    samples: u16,
    format: u16,
    traces: usize,
    ebcdic: bool,
) -> Vec<u8> {
    let put = |b: &mut Vec<u8>, o: usize, v: u16| {
        let bytes = if big_endian {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        };
        b[o..o + 2].copy_from_slice(&bytes);
    };
    let bps = match format {
        3 | 11 => 2,
        6 | 9 | 12 => 8,
        7 | 15 => 3,
        8 | 16 => 1,
        _ => 4,
    };
    let trace_len = 240 + samples as usize * bps;
    let mut b = vec![0u8; 3600 + traces * trace_len];
    let text = "C 1 CLIENT: TEST";
    for (i, ch) in text.bytes().enumerate() {
        b[i] = if ebcdic {
            match ch {
                b'C' => 0xC3,
                b' ' => 0x40,
                b'1' => 0xF1,
                b':' => 0x7A,
                c if c.is_ascii_uppercase() => {
                    0xC1 + (c - b'A') + if c > b'I' { 7 } else { 0 } + if c > b'R' { 8 } else { 0 }
                }
                _ => 0x40,
            }
        } else {
            ch
        };
    }
    put(&mut b, 3216, interval_us);
    put(&mut b, 3220, samples);
    put(&mut b, 3224, format);
    if traces > 0 {
        for (o, v) in [(156, 2024), (158, 100), (160, 12), (162, 34), (164, 56)] {
            put(&mut b, 3600 + o, v);
        }
    }
    b
}

#[tokio::test]
async fn segy_big_endian_reads_rate_samples_and_traces() {
    let h = segy::read_header(&MemRanged(segy(true, 500, 1000, 5, 3, true)))
        .await
        .unwrap();
    assert_eq!(h.sample_rate_hz, Some(2000.0));
    assert_eq!(h.samples_per_trace, Some(1000));
    assert_eq!(h.channel_count, Some(3));
    assert_eq!(h.duration_s, Some(0.5));
    let j = h.json.unwrap();
    assert_eq!(j["binary"]["byte_order"], "big");
    assert!(j["textual_header"].as_str().unwrap().starts_with("C 1"));
}

#[tokio::test]
async fn segy_little_endian_is_detected() {
    let h = segy::read_header(&MemRanged(segy(false, 1000, 200, 5, 2, false)))
        .await
        .unwrap();
    assert_eq!(h.sample_rate_hz, Some(1000.0));
    assert_eq!(h.channel_count, Some(2));
    assert_eq!(h.json.unwrap()["binary"]["byte_order"], "little");
}

#[tokio::test]
async fn segy_start_time_comes_from_the_first_trace() {
    let h = segy::read_header(&MemRanged(segy(true, 500, 1000, 5, 1, false)))
        .await
        .unwrap();
    let start = Utc.with_ymd_and_hms(2024, 4, 9, 12, 34, 56).unwrap();
    assert_eq!(h.start_time, Some(start));
    assert_eq!(
        h.end_time,
        Some(start + chrono::Duration::milliseconds(500))
    );
}

#[tokio::test]
async fn segy_truncated_is_an_error() {
    assert!(segy::read_header(&MemRanged(vec![0u8; 100])).await.is_err());
}

#[test]
fn split_name_and_format() {
    assert_eq!(
        split_name("a/b/x.SGY"),
        ("x.SGY".to_string(), "sgy".to_string())
    );
    assert_eq!(split_name("README"), ("README".to_string(), String::new()));
    assert_eq!(format_of_extension("he5"), "hdf5");
    assert_eq!(format_of_extension("dat"), "file");
}
