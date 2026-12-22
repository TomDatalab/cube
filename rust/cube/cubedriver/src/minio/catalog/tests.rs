use chrono::{TimeZone, Utc};

use super::*;

/// Builds a SEG-Y file with zeroed samples. The first trace header carries
/// 2024-04-09 (day 100) 12:34:56. Reused by the folder builder tests.
pub(crate) fn segy(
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

/// Property value of a TDMS fixture.
pub(super) enum TdmsValue {
    F64(f64),
    I32(i32),
    Str(String),
    Time(chrono::DateTime<Utc>),
}

/// Builds a little-endian single-segment TDMS file (no raw data bytes, only
/// the metadata): a root object with `props_root`, one group and `channels`
/// channels, each with a raw index of `samples` f64 values. Reused by the
/// folder builder tests.
pub(super) fn tdms(props_root: &[(&str, TdmsValue)], channels: usize, samples: u64) -> Vec<u8> {
    fn string(b: &mut Vec<u8>, s: &str) {
        b.extend((s.len() as u32).to_le_bytes());
        b.extend(s.as_bytes());
    }
    let mut m = Vec::new();
    m.extend((channels as u32 + 2).to_le_bytes());
    // Root.
    string(&mut m, "/");
    m.extend(0xFFFF_FFFFu32.to_le_bytes());
    m.extend((props_root.len() as u32).to_le_bytes());
    for (name, v) in props_root {
        string(&mut m, name);
        match v {
            TdmsValue::F64(x) => {
                m.extend(10u32.to_le_bytes());
                m.extend(x.to_le_bytes());
            }
            TdmsValue::I32(x) => {
                m.extend(3u32.to_le_bytes());
                m.extend(x.to_le_bytes());
            }
            TdmsValue::Str(s) => {
                m.extend(0x20u32.to_le_bytes());
                string(&mut m, s);
            }
            TdmsValue::Time(t) => {
                let epoch = Utc.with_ymd_and_hms(1904, 1, 1, 0, 0, 0).unwrap();
                m.extend(0x44u32.to_le_bytes());
                m.extend(0u64.to_le_bytes()); // fraction
                m.extend((*t - epoch).num_seconds().to_le_bytes());
            }
        }
    }
    // Group.
    string(&mut m, "/'Group'");
    m.extend(0xFFFF_FFFFu32.to_le_bytes());
    m.extend(0u32.to_le_bytes());
    for c in 0..channels {
        string(&mut m, &format!("/'Group'/'Ch{c}'"));
        m.extend(20u32.to_le_bytes()); // index length: type + dim + count
        m.extend(10u32.to_le_bytes()); // f64
        m.extend(1u32.to_le_bytes());
        m.extend(samples.to_le_bytes());
        m.extend(0u32.to_le_bytes());
    }
    let mut b = b"TDSm".to_vec();
    b.extend((1u32 << 1 | 1 << 2 | 1 << 3).to_le_bytes()); // metadata, new obj list, raw data
    b.extend(4713u32.to_le_bytes());
    b.extend((m.len() as u64).to_le_bytes()); // next segment: no raw data
    b.extend((m.len() as u64).to_le_bytes()); // raw data offset
    b.extend(m);
    b
}

#[tokio::test]
async fn tdms_reads_vendor_properties() {
    let start = Utc.with_ymd_and_hms(2021, 11, 1, 0, 0, 0).unwrap();
    let props = [
        ("SamplingFrequency[Hz]", TdmsValue::F64(1000.0)),
        ("SpatialResolution[m]", TdmsValue::F64(1.02)),
        ("GaugeLength", TdmsValue::F64(10.0)),
        ("GPSTimeStamp", TdmsValue::Time(start)),
        ("name", TdmsValue::Str("iDAS".into())),
    ];
    let h = tdms::read_header(&MemRanged(tdms(&props, 4, 30000)))
        .await
        .unwrap();
    assert_eq!(h.sample_rate_hz, Some(1000.0));
    assert_eq!(h.channel_spacing_m, Some(1.02));
    assert_eq!(h.gauge_length_m, Some(10.0));
    assert_eq!(h.start_time, Some(start));
    assert_eq!(h.channel_count, Some(4));
    assert_eq!(h.samples_per_trace, Some(30000));
    assert_eq!(h.duration_s, Some(30.0));
    assert_eq!(h.end_time, Some(start + chrono::Duration::seconds(30)));
    assert_eq!(h.instrument.as_deref(), Some("iDAS"));
    let j = h.json.unwrap();
    assert_eq!(j["objects"]["/"]["GaugeLength"], 10.0);
}

#[tokio::test]
async fn tdms_without_known_properties_still_counts_channels() {
    let h = tdms::read_header(&MemRanged(tdms(&[], 3, 100)))
        .await
        .unwrap();
    assert_eq!(h.channel_count, Some(3));
    assert_eq!(h.sample_rate_hz, None);
}

#[tokio::test]
async fn tdms_without_channel_objects_has_no_channel_count() {
    let h = tdms::read_header(&MemRanged(tdms(&[], 0, 100)))
        .await
        .unwrap();
    assert_eq!(h.channel_count, None);
}

/// A DAQmx (format changing scaler 0x1269, digital line 0x126A) channel
/// followed by a regular one: the header must not fail on the DAQmx index.
fn tdms_daqmx(marker: u32) -> Vec<u8> {
    fn string(b: &mut Vec<u8>, s: &str) {
        b.extend((s.len() as u32).to_le_bytes());
        b.extend(s.as_bytes());
    }
    let scaler_len = if marker == 0x1269 { 20 } else { 17 };
    let mut m = Vec::new();
    m.extend(3u32.to_le_bytes());
    string(&mut m, "/");
    m.extend(0xFFFF_FFFFu32.to_le_bytes());
    m.extend(1u32.to_le_bytes());
    string(&mut m, "SamplingFrequency");
    m.extend(10u32.to_le_bytes());
    m.extend(250.0f64.to_le_bytes());
    string(&mut m, "/'Group'/'Dq'");
    m.extend(marker.to_le_bytes());
    m.extend(3u32.to_le_bytes()); // data type
    m.extend(1u32.to_le_bytes()); // dimension
    m.extend(500u64.to_le_bytes()); // chunk size
    m.extend(2u32.to_le_bytes()); // scalers
    m.extend(vec![0u8; 2 * scaler_len]);
    m.extend(1u32.to_le_bytes()); // raw data widths
    m.extend(4u32.to_le_bytes());
    m.extend(0u32.to_le_bytes()); // no properties
    string(&mut m, "/'Group'/'Ch1'");
    m.extend(0u32.to_le_bytes()); // same index as the previous object
    m.extend(0u32.to_le_bytes());
    let mut b = b"TDSm".to_vec();
    b.extend((1u32 << 1 | 1 << 2 | 1 << 3).to_le_bytes());
    b.extend(4713u32.to_le_bytes());
    b.extend((m.len() as u64).to_le_bytes());
    b.extend((m.len() as u64).to_le_bytes());
    b.extend(m);
    b
}

#[tokio::test]
async fn tdms_daqmx_indexes_are_skipped() {
    for marker in [0x1269, 0x126A] {
        let h = tdms::read_header(&MemRanged(tdms_daqmx(marker)))
            .await
            .unwrap();
        assert_eq!(h.channel_count, Some(2), "marker {marker:#x}");
        assert_eq!(h.samples_per_trace, Some(500));
        assert_eq!(h.sample_rate_hz, Some(250.0));
        assert_eq!(h.duration_s, Some(2.0));
    }
}

#[tokio::test]
async fn tdms_continuous_file_counts_all_segments_and_names_the_idas() {
    // das-dts: 16 values per channel per segment, 32 bytes of raw data per
    // channel pair here, later segments without metadata.
    let props = [
        ("name", TdmsValue::Str("OOIPacCity_UTC_20211101_154451.423".into())),
        ("SamplingFrequency[Hz]", TdmsValue::F64(200.0)),
        ("iDASVersion", TdmsValue::Str("2.6.0.180".into())),
    ];
    let mut b = tdms(&props, 2, 16);
    let meta_len = u64::from_le_bytes(b[20..28].try_into().unwrap());
    let data = 256u64;
    b[12..20].copy_from_slice(&(meta_len + data).to_le_bytes());
    b.extend(vec![0u8; data as usize]);
    for _ in 0..2 {
        let mut lead = b"TDSm".to_vec();
        lead.extend((1u32 << 3).to_le_bytes());
        lead.extend(4713u32.to_le_bytes());
        lead.extend(data.to_le_bytes());
        lead.extend(0u64.to_le_bytes());
        b.extend(lead);
        b.extend(vec![0u8; data as usize]);
    }
    let h = tdms::read_header(&MemRanged(b)).await.unwrap();
    assert_eq!(h.samples_per_trace, Some(48));
    assert_eq!(h.duration_s, Some(0.24));
    assert_eq!(h.instrument.as_deref(), Some("iDAS 2.6.0.180"));
}

/// `channels` i16 channels of 16 values per chunk, `chunks` chunks of raw
/// data in the first segment.
fn tdms_i16(channels: usize, chunks: usize) -> Vec<u8> {
    let mut b = tdms(&[("SamplingFrequency", TdmsValue::F64(200.0))], channels, 16);
    // Channel indexes are (len 20, type 10, dim 1, count): make them i16.
    let mut at = 28;
    while let Some(i) = b[at..].windows(8).position(|w| w == [20, 0, 0, 0, 10, 0, 0, 0]) {
        b[at + i + 4] = 2;
        at += i + 8;
    }
    let meta_len = u64::from_le_bytes(b[20..28].try_into().unwrap());
    let data = (channels * 16 * 2 * chunks) as u64;
    b[12..20].copy_from_slice(&(meta_len + data).to_le_bytes());
    b.extend(vec![0u8; data as usize]);
    b
}

#[tokio::test]
async fn tdms_counts_the_chunks_of_a_segment() {
    let h = tdms::read_header(&MemRanged(tdms_i16(4, 15))).await.unwrap();
    assert_eq!(h.samples_per_trace, Some(240));
    assert_eq!(h.duration_s, Some(1.2));
}

#[tokio::test]
async fn tdms_open_ended_segment_runs_to_the_file_end() {
    let mut b = tdms_i16(4, 15);
    b[12..20].copy_from_slice(&u64::MAX.to_le_bytes());
    let h = tdms::read_header(&MemRanged(b)).await.unwrap();
    assert_eq!(h.samples_per_trace, Some(240));
}

#[tokio::test]
async fn tdms_segments_are_multiplied_only_when_the_second_is_alike() {
    let lead = |toc: u32, next: u64| {
        let mut l = b"TDSm".to_vec();
        l.extend(toc.to_le_bytes());
        l.extend(4713u32.to_le_bytes());
        l.extend(next.to_le_bytes());
        l.extend(0u64.to_le_bytes());
        l
    };
    let data = 4 * 16 * 2 * 2u64;
    // Second segment without metadata and with the same raw size: 2 x 32.
    let mut b = tdms_i16(4, 2);
    b.extend(lead(1 << 3, data));
    b.extend(vec![0u8; data as usize]);
    let h = tdms::read_header(&MemRanged(b)).await.unwrap();
    assert_eq!(h.samples_per_trace, Some(64));
    assert_eq!(h.json.as_ref().unwrap()["segments_assumed"], true);
    // Second segment with metadata: only the first one is counted.
    let mut b = tdms_i16(4, 2);
    b.extend(lead(1 << 3 | 1 << 1 | 1 << 2, data));
    b.extend(vec![0u8; data as usize]);
    let h = tdms::read_header(&MemRanged(b)).await.unwrap();
    assert_eq!(h.samples_per_trace, Some(32));
    assert_eq!(h.json.as_ref().unwrap()["segments_assumed"], false);
}

#[test]
fn tdms_real_numbers_of_a_silixa_file() {
    // 32448 channels, 16 values per chunk, i16, 194688000 raw bytes.
    let n = tdms::samples_in_segment(16, 32448 * 16 * 2, 194_688_000);
    assert_eq!(n, 3000);
    assert_eq!(n as f64 / 200.0, 15.0);
}

#[tokio::test]
async fn tdms_number_of_channels_property_wins() {
    let props = [("NumberOfChannels", TdmsValue::I32(7))];
    let h = tdms::read_header(&MemRanged(tdms(&props, 3, 100)))
        .await
        .unwrap();
    assert_eq!(h.channel_count, Some(7));
}

#[tokio::test]
async fn tdms_bad_tag_is_an_error() {
    let mut b = tdms(&[], 1, 10);
    b[..4].copy_from_slice(b"XXXX");
    assert!(tdms::read_header(&MemRanged(b)).await.is_err());
}

#[tokio::test]
async fn tdms_metadata_too_large_is_an_error() {
    use std::sync::atomic::{AtomicU64, Ordering};
    struct Counting(MemRanged, AtomicU64);
    #[async_trait::async_trait]
    impl Ranged for Counting {
        fn size(&self) -> u64 {
            self.0.size()
        }
        async fn read(&self, offset: u64, len: u64) -> crate::error::Result<Vec<u8>> {
            let v = self.0.read(offset, len).await?;
            self.1.fetch_add(v.len() as u64, Ordering::SeqCst);
            Ok(v)
        }
    }
    let mut b = tdms(&[], 1, 10);
    b[20..28].copy_from_slice(&(HEADER_MAX_BYTES + 1).to_le_bytes());
    b.resize(HEADER_MAX_BYTES as usize + 100, 0);
    let r = Counting(MemRanged(b), AtomicU64::new(0));
    assert!(tdms::read_header(&r).await.is_err());
    assert!(r.1.load(Ordering::SeqCst) < 1024 * 1024);
}

#[tokio::test]
async fn tdms_without_metadata_flag_gives_an_empty_header() {
    // ToC without kTocMetaData: only the lead-in, header stays empty.
    let mut b = tdms(&[], 1, 10);
    b[4..8].copy_from_slice(&(1u32 << 3).to_le_bytes());
    let h = tdms::read_header(&MemRanged(b)).await.unwrap();
    assert_eq!(h, Header::default());
}

// ---- HDF5 ----

use std::sync::Arc;

use crate::error::Result;
use hdf5_writer::{
    AttributeBuilder, DatasetBuilder, FilterDescription, Hdf5Builder, WriteOptions, FILTER_DEFLATE,
};

fn h5_bytes(b: Hdf5Builder) -> Vec<u8> {
    b.into_plan().unwrap().encode(WriteOptions::default()).unwrap()
}

/// 2-D f32 dataset of zeros, chunked and deflated (the writer needs the values).
fn zeros_f32(name: &str, rows: u64, cols: u64) -> DatasetBuilder {
    DatasetBuilder::typed::<f32>(name, vec![rows, cols])
        .chunked(vec![rows.min(1000), cols])
        .filter(FilterDescription { id: FILTER_DEFLATE, name: None, client_data: vec![1] })
        .raw_data(vec![0u8; (rows * cols * 4) as usize])
}

/// PRODML-like acquisition; the raw data is zeros, deflated so the file stays small.
fn prodml_builder() -> Hdf5Builder {
    Hdf5Builder::new()
        .group_attribute("Acquisition", AttributeBuilder::scalar("PulseRate", 2000.0_f64).unwrap())
        .group_attribute(
            "Acquisition",
            AttributeBuilder::scalar("SpatialSamplingInterval", 1.0_f64).unwrap(),
        )
        .group_attribute("Acquisition", AttributeBuilder::scalar("GaugeLength", 10.0_f64).unwrap())
        .group_attribute("Acquisition", AttributeBuilder::scalar("NumberOfLoci", 500_i64).unwrap())
        .group_attribute(
            "Acquisition",
            AttributeBuilder::fixed_string("MeasurementStartTime", "2024-08-01T10:00:00Z"),
        )
        .dataset(zeros_f32("Acquisition/Raw[0]/RawData", 60000, 500))
}

#[tokio::test]
async fn hdf5_reads_prodml_acquisition() {
    let bytes = h5_bytes(prodml_builder());
    let h = hdf5::read_header(Arc::new(MemRanged(bytes))).await.unwrap();
    let start = Utc.with_ymd_and_hms(2024, 8, 1, 10, 0, 0).unwrap();
    assert_eq!(h.sample_rate_hz, Some(2000.0));
    assert_eq!(h.channel_spacing_m, Some(1.0));
    assert_eq!(h.gauge_length_m, Some(10.0));
    assert_eq!(h.channel_count, Some(500));
    assert_eq!(h.samples_per_trace, Some(60000));
    assert_eq!(h.start_time, Some(start));
    assert_eq!(h.end_time, Some(start + chrono::Duration::seconds(30)));
    assert_eq!(h.duration_s, Some(30.0));
    let json = h.json.unwrap();
    assert_eq!(json["attributes"]["/Acquisition"]["PulseRate"], 2000.0);
    assert_eq!(json["datasets"]["/Acquisition/Raw[0]/RawData"]["shape"][0], 60000);
}

/// Names as a Silixa iDAS ProdML file holds them (das-dts): the acquisition
/// has PulseRate 16000 and the acquisition-wide start, while the output rate
/// and this file's part times sit deeper.
#[tokio::test]
async fn hdf5_silixa_prefers_output_rate_part_times_and_company() {
    let b = Hdf5Builder::new()
        .group_attribute("Acquisition", AttributeBuilder::scalar("PulseRate", 16000.0_f64).unwrap())
        .group_attribute("Acquisition", AttributeBuilder::fixed_string("MeasurementStartTime", "2024-08-03T20:59:10.059652+00:00"))
        .group_attribute("Acquisition", AttributeBuilder::fixed_string("ServiceCompanyName", "Silixa"))
        .group_attribute("Acquisition/Raw[0]", AttributeBuilder::scalar("OutputDataRate", 1000.0_f64).unwrap())
        .group_attribute("Acquisition/Raw[0]", AttributeBuilder::scalar("NumberOfLoci", 1600_i64).unwrap())
        .dataset(
            zeros_f32("Acquisition/Raw[0]/RawData", 60000, 1600)
                .attribute(AttributeBuilder::fixed_string("PartStartTime", "2024-08-04T00:00:10.059654+00:00"))
                .attribute(AttributeBuilder::fixed_string("PartEndTime", "2024-08-04T00:01:10.058654+00:00")),
        );
    let h = hdf5::read_header(Arc::new(MemRanged(h5_bytes(b)))).await.unwrap();
    assert_eq!(h.sample_rate_hz, Some(1000.0));
    assert_eq!(h.start_time, Some(Utc.with_ymd_and_hms(2024, 8, 4, 0, 0, 10).unwrap() + chrono::Duration::microseconds(59654)));
    assert_eq!(h.duration_s, Some(59.999));
    assert_eq!(h.instrument.as_deref(), Some("Silixa"));
}

#[tokio::test]
async fn hdf5_without_attributes_uses_the_dataset_shape() {
    let bytes = h5_bytes(Hdf5Builder::new().dataset(zeros_f32("data", 1000, 64)));
    let h = hdf5::read_header(Arc::new(MemRanged(bytes))).await.unwrap();
    assert_eq!(h.channel_count, Some(64));
    assert_eq!(h.samples_per_trace, Some(1000));
    assert_eq!(h.sample_rate_hz, None);
    assert_eq!(h.start_time, None);
}

struct Counting {
    inner: MemRanged,
    read: Arc<std::sync::atomic::AtomicU64>,
}

#[async_trait::async_trait]
impl Ranged for Counting {
    fn size(&self) -> u64 {
        self.inner.size()
    }

    async fn read(&self, offset: u64, len: u64) -> Result<Vec<u8>> {
        let v = self.inner.read(offset, len).await?;
        self.read.fetch_add(v.len() as u64, std::sync::atomic::Ordering::SeqCst);
        Ok(v)
    }
}

#[tokio::test]
async fn hdf5_reads_only_ranges() {
    let pad = vec![0f32; 5 * 1024 * 1024]; // 20 MiB
    let bytes = h5_bytes(
        prodml_builder().dataset(DatasetBuilder::typed_data("Pad", vec![pad.len() as u64], &pad).unwrap()),
    );
    assert!(bytes.len() > 20 * 1024 * 1024);
    let read = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let r = Counting { inner: MemRanged(bytes), read: read.clone() };
    let h = hdf5::read_header(Arc::new(r)).await.unwrap();
    assert_eq!(h.channel_count, Some(500));
    let n = read.load(std::sync::atomic::Ordering::SeqCst);
    assert!(n < 1024 * 1024, "read {n} bytes");
}

#[tokio::test]
async fn hdf5_not_hdf5_is_an_error() {
    let junk: Vec<u8> = (0..4096u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    assert!(hdf5::read_header(Arc::new(MemRanged(junk))).await.is_err());
}

#[tokio::test]
async fn hdf5_over_budget_is_an_error() {
    let bytes = h5_bytes(prodml_builder());
    // A zero budget fails at the first block.
    let e = hdf5::read_header_with_budget(Arc::new(MemRanged(bytes)), 0)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("HEADER_MAX_BYTES"), "{e}");
}

/// Fails every read that starts after `ok_until`.
struct FailingAfter(MemRanged, u64);

#[async_trait::async_trait]
impl Ranged for FailingAfter {
    fn size(&self) -> u64 {
        self.0.size()
    }

    async fn read(&self, offset: u64, len: u64) -> Result<Vec<u8>> {
        if offset >= self.1 {
            return Err(crate::error::DriverError::Query("connection reset".into()));
        }
        self.0.read(offset, len).await
    }
}

#[tokio::test]
async fn hdf5_range_failure_is_an_error() {
    let bytes = h5_bytes(prodml_builder());
    let e = hdf5::read_header(Arc::new(FailingAfter(MemRanged(bytes), 0)))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("connection reset"), "{e}");
}

#[tokio::test]
async fn hdf5_range_failure_mid_walk_is_an_error() {
    // 100 datasets with 2 KiB attributes: the headers span several blocks.
    let mut b = Hdf5Builder::new();
    for i in 0..100 {
        b = b.dataset(
            DatasetBuilder::typed_data(format!("d{i}"), vec![1], &[1f32])
                .unwrap()
                .attribute(AttributeBuilder::fixed_string("note", "x".repeat(2048))),
        );
    }
    let bytes = h5_bytes(b);
    assert!(hdf5::read_header(Arc::new(MemRanged(bytes.clone()))).await.is_ok());
    let r = hdf5::read_header(Arc::new(FailingAfter(MemRanged(bytes), 64 * 1024))).await;
    let e = r.unwrap_err();
    assert!(e.to_string().contains("connection reset"), "{e}");
}

#[tokio::test]
async fn tdms_huge_duration_is_no_panic() {
    // A tiny rate makes an end time past chrono's range: no end time, no panic.
    let start = Utc.with_ymd_and_hms(2021, 11, 1, 0, 0, 0).unwrap();
    let props = [
        ("SamplingFrequency", TdmsValue::F64(1e-300)),
        ("GPSTimeStamp", TdmsValue::Time(start)),
    ];
    let h = tdms::read_header(&MemRanged(tdms(&props, 1, 1000)))
        .await
        .unwrap();
    assert_eq!(h.start_time, Some(start));
    assert_eq!(h.end_time, None);
}

#[test]
fn hdf5_numeric_times_in_any_unit() {
    let want = Utc.with_ymd_and_hms(2023, 11, 14, 22, 13, 20).unwrap();
    for x in [1.7e9, 1.7e12, 1.7e15, 1.7e18] {
        let t = hdf5::parse_time(&serde_json::json!(x)).unwrap();
        assert!((t - want).num_milliseconds().abs() < 1, "{x}: {t}");
    }
}

/// Fails every read as the store would (a connection error).
struct StoreDown(MemRanged);

#[async_trait::async_trait]
impl Ranged for StoreDown {
    fn size(&self) -> u64 {
        self.0.size()
    }

    async fn read(&self, _offset: u64, _len: u64) -> Result<Vec<u8>> {
        Err(crate::error::DriverError::Connection {
            pool_name: "minio".into(),
            message: "connection reset".into(),
        })
    }
}

#[tokio::test]
async fn hdf5_store_failure_is_retryable_and_a_format_error_is_not() {
    let bytes = h5_bytes(prodml_builder());
    let e = hdf5::read_header(Arc::new(StoreDown(MemRanged(bytes))))
        .await
        .unwrap_err();
    assert!(retryable(&e), "{e:?}");
    let e = hdf5::read_header(Arc::new(MemRanged(vec![0u8; 4096])))
        .await
        .unwrap_err();
    assert!(!retryable(&e), "{e:?}");
}
