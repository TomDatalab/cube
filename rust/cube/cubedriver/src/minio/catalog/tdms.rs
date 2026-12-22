//! TDMS header reader: the lead-in and the metadata of the first segment
//! (object paths, raw data indexes and properties), read with two Range reads.

use chrono::{DateTime, Duration, TimeZone, Utc};
use serde_json::{json, Map, Value};

use super::{Header, Ranged, HEADER_MAX_BYTES};
use crate::error::{DriverError, Result};

const LEAD_IN: u64 = 28;
const TOC_META_DATA: u32 = 1 << 1;
const TOC_NEW_OBJ_LIST: u32 = 1 << 2;
const TOC_BIG_ENDIAN: u32 = 1 << 6;
const MAX_OBJECTS_IN_JSON: usize = 200;

fn err(msg: impl Into<String>) -> DriverError {
    DriverError::Query(msg.into())
}

enum Val {
    Int(i64),
    UInt(u64),
    Float(f64),
    Str(String),
    Bool(bool),
    Time(DateTime<Utc>),
}

impl Val {
    fn as_f64(&self) -> Option<f64> {
        match self {
            Val::Int(v) => Some(*v as f64),
            Val::UInt(v) => Some(*v as f64),
            Val::Float(v) => Some(*v),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            Val::Int(v) => Some(*v),
            Val::UInt(v) => i64::try_from(*v).ok(),
            Val::Float(v) if v.fract() == 0.0 => Some(*v as i64),
            _ => None,
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Val::Int(v) => json!(v),
            Val::UInt(v) => json!(v),
            Val::Float(v) => json!(v), // NaN and infinities become null
            Val::Str(v) => json!(v),
            Val::Bool(v) => json!(v),
            Val::Time(v) => json!(v.to_rfc3339()),
        }
    }
}

struct Object {
    path: String,
    segments: usize,
    /// Value count of the raw data index, when the object has one.
    samples: Option<u64>,
    /// Bytes those values take in one chunk of raw data (None: unknown, as
    /// in DAQmx indexes).
    raw_bytes: Option<u64>,
    props: Vec<(String, Val)>,
}

struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
    big: bool,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|e| *e <= self.b.len())
            .ok_or_else(|| err("TDMS metadata is truncated"))?;
        let s = &self.b[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn arr<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }

    fn u32(&mut self) -> Result<u32> {
        let a = self.arr()?;
        Ok(if self.big {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        })
    }

    fn u64(&mut self) -> Result<u64> {
        let a = self.arr()?;
        Ok(if self.big {
            u64::from_be_bytes(a)
        } else {
            u64::from_le_bytes(a)
        })
    }

    fn string(&mut self) -> Result<String> {
        let n = self.u32()? as usize;
        let s = self.take(n)?;
        std::str::from_utf8(s)
            .map(str::to_string)
            .map_err(|_| err("TDMS string is not valid UTF-8"))
    }

    fn value(&mut self, ty: u32) -> Result<Val> {
        macro_rules! num {
            ($t:ty, $n:expr, $v:ident) => {{
                let a = self.arr::<$n>()?;
                let x = if self.big {
                    <$t>::from_be_bytes(a)
                } else {
                    <$t>::from_le_bytes(a)
                };
                Val::$v(x.into())
            }};
        }
        Ok(match ty {
            1 => num!(i8, 1, Int),
            2 => num!(i16, 2, Int),
            3 => num!(i32, 4, Int),
            4 => num!(i64, 8, Int),
            5 => num!(u8, 1, UInt),
            6 => num!(u16, 2, UInt),
            7 => num!(u32, 4, UInt),
            8 => num!(u64, 8, UInt),
            9 | 0x19 => num!(f32, 4, Float),
            10 | 0x1A => num!(f64, 8, Float),
            0x20 => Val::Str(self.string()?),
            0x21 => Val::Bool(self.take(1)?[0] != 0),
            0x44 => {
                // Little endian files store the fraction before the seconds.
                let (frac, secs) = if self.big {
                    let s = self.u64()? as i64;
                    (self.u64()?, s)
                } else {
                    let f = self.u64()?;
                    (f, self.u64()? as i64)
                };
                let nanos = ((frac as u128 * 1_000_000_000) >> 64) as i64;
                let epoch = Utc.with_ymd_and_hms(1904, 1, 1, 0, 0, 0).unwrap();
                let t = Duration::try_seconds(secs)
                    .and_then(|d| epoch.checked_add_signed(d))
                    .and_then(|t| t.checked_add_signed(Duration::nanoseconds(nanos)))
                    .ok_or_else(|| err("TDMS timestamp out of range"))?;
                Val::Time(t)
            }
            other => return Err(err(format!("unsupported TDMS property type 0x{other:X}"))),
        })
    }
}

/// Bytes of one value of a fixed-size TDMS type.
fn type_size(ty: u32) -> Option<u64> {
    match ty {
        1 | 5 | 0x21 => Some(1),
        2 | 6 => Some(2),
        3 | 7 | 9 | 0x19 => Some(4),
        4 | 8 | 10 | 0x1A => Some(8),
        0x44 => Some(16),
        _ => None,
    }
}

/// Values per channel in a segment's raw data. A chunk holds `value_count`
/// values of every channel (`chunk_bytes`); a segment holds as many chunks as
/// its raw bytes allow, the last one possibly partial, so the count is
/// proportional rather than whole chunks. Unknown sizes or no raw data count
/// one chunk.
pub(crate) fn samples_in_segment(value_count: u64, chunk_bytes: u64, data_bytes: u64) -> u64 {
    if chunk_bytes == 0 || data_bytes == 0 {
        return value_count;
    }
    let n = value_count as u128 * data_bytes as u128 / chunk_bytes as u128;
    u64::try_from(n).unwrap_or(u64::MAX).max(1)
}

/// Segments of `/'group'/'channel'`; quotes inside a name are doubled.
fn path_segments(path: &str) -> usize {
    let mut n = 0;
    let mut in_quote = false;
    let mut it = path.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\'' {
            if in_quote && it.peek() == Some(&'\'') {
                it.next();
            } else {
                if !in_quote {
                    n += 1;
                }
                in_quote = !in_quote;
            }
        }
    }
    n
}

/// Lower case, no spaces, no trailing bracketed unit.
fn norm(name: &str) -> String {
    let base = match name.find('[') {
        Some(i) => &name[..i],
        None => name,
    };
    base.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn parse_objects(meta: &[u8], big: bool) -> Result<Vec<Object>> {
    let mut c = Cursor {
        b: meta,
        pos: 0,
        big,
    };
    let count = c.u32()?;
    let mut objects: Vec<Object> = Vec::new();
    let mut last_samples: Option<u64> = None;
    let mut last_bytes: Option<u64> = None;
    for _ in 0..count {
        let path = c.string()?;
        let index = c.u32()?;
        let mut raw_bytes = None;
        let samples = match index {
            0xFFFF_FFFF => None,
            0 => {
                raw_bytes = last_bytes;
                last_samples
            }
            0x1269 | 0x126A => {
                // DAQmx: the marker is not a length. Skip type, dimension, chunk
                // size, the scaler vector and the raw data width vector; the
                // chunk size is the value count.
                let scaler_len = if index == 0x1269 { 20 } else { 17 };
                let _ty = c.u32()?;
                let _dim = c.u32()?;
                let n = c.u64()?;
                let scalers = c.u32()? as usize;
                c.take(scalers.checked_mul(scaler_len).ok_or_else(|| err("TDMS DAQmx scaler count overflows"))?)?;
                let widths = c.u32()? as usize;
                c.take(widths.checked_mul(4).ok_or_else(|| err("TDMS DAQmx width count overflows"))?)?;
                last_samples = Some(n);
                last_bytes = None;
                Some(n)
            }
            len => {
                let start = c.pos;
                let ty = c.u32()?;
                let _dim = c.u32()?;
                let n = c.u64()?;
                let total = if ty == 0x20 { Some(c.u64()?) } else { None };
                raw_bytes = total.or_else(|| type_size(ty).and_then(|w| w.checked_mul(n)));
                // The declared length counts its own 4 bytes and wins over what was parsed.
                c.pos = start;
                c.take((len as usize).saturating_sub(4))?;
                last_samples = Some(n);
                last_bytes = raw_bytes;
                Some(n)
            }
        };
        let nprops = c.u32()?;
        let mut props = Vec::new();
        for _ in 0..nprops {
            let name = c.string()?;
            let ty = c.u32()?;
            props.push((name, c.value(ty)?));
        }
        objects.push(Object {
            segments: path_segments(&path),
            path,
            samples,
            raw_bytes,
            props,
        });
    }
    Ok(objects)
}

/// First property found wins: root, then groups, then the first channel.
fn find<'a>(objects: &'a [Object], names: &[&str]) -> Option<&'a Val> {
    let first_channel = objects.iter().find(|o| o.segments == 2);
    let scopes = objects
        .iter()
        .filter(|o| o.segments == 0)
        .chain(objects.iter().filter(|o| o.segments == 1))
        .chain(first_channel);
    for o in scopes {
        for want in names {
            let want = norm(want);
            if let Some((_, v)) = o.props.iter().find(|(n, _)| norm(n) == want) {
                return Some(v);
            }
        }
    }
    None
}

pub async fn read_header(r: &dyn Ranged) -> Result<Header> {
    let size = r.size();
    let lead = r.read(0, LEAD_IN.min(size)).await?;
    if lead.len() < LEAD_IN as usize {
        return Err(err(format!(
            "TDMS file too short: {} bytes, the lead-in needs {LEAD_IN}",
            lead.len()
        )));
    }
    if &lead[..4] != b"TDSm" {
        return Err(err("not a TDMS file: missing TDSm tag"));
    }
    let toc = u32::from_le_bytes(lead[4..8].try_into().unwrap());
    let big = toc & TOC_BIG_ENDIAN != 0;
    let u64_at = |o: usize| {
        let a: [u8; 8] = lead[o..o + 8].try_into().unwrap();
        if big {
            u64::from_be_bytes(a)
        } else {
            u64::from_le_bytes(a)
        }
    };
    let next_segment = u64_at(12);
    let raw_offset = u64_at(20);

    if toc & TOC_META_DATA == 0 {
        return Ok(Header::default());
    }
    if raw_offset > HEADER_MAX_BYTES {
        return Err(err(format!(
            "TDMS metadata is {raw_offset} bytes, above the {HEADER_MAX_BYTES} byte limit"
        )));
    }
    if LEAD_IN + raw_offset > size {
        return Err(err("TDMS file is truncated: metadata goes past the end"));
    }
    let meta = r.read(LEAD_IN, raw_offset).await?;
    if (meta.len() as u64) < raw_offset {
        return Err(err("TDMS file is truncated: metadata goes past the end"));
    }
    let objects = parse_objects(&meta, big)?;

    let f64_of = |names: &[&str]| find(&objects, names).and_then(Val::as_f64);
    let sample_rate_hz = f64_of(&["SamplingFrequency", "SampleRate"])
        .or_else(|| {
            f64_of(&["wf_increment"])
                .filter(|v| *v > 0.0)
                .map(|v| 1.0 / v)
        })
        .filter(|v| v.is_finite() && *v > 0.0);
    let channel_spacing_m = f64_of(&[
        "SpatialResolution",
        "SpatialSamplingInterval",
        "ChannelSpacing",
    ]);
    let gauge_length_m = f64_of(&["GaugeLength"]);
    let start_time = find(
        &objects,
        &["GPSTimeStamp", "CPUTimeStamp", "wf_start_time", "StartTime"],
    )
    .and_then(|v| match v {
        Val::Time(t) => Some(*t),
        _ => None,
    });
    let channel_count = find(&objects, &["NumberOfChannels", "NumberOfLoci"])
        .and_then(Val::as_i64)
        .or_else(|| {
            // No channel objects is unknown, not zero channels.
            let n = objects.iter().filter(|o| o.segments == 2).count() as i64;
            (n > 0).then_some(n)
        });
    // Raw bytes of the first segment; an open-ended one runs to the file end.
    let data_len = if next_segment == u64::MAX {
        size.saturating_sub(LEAD_IN).saturating_sub(raw_offset)
    } else {
        next_segment.saturating_sub(raw_offset).min(size.saturating_sub(LEAD_IN + raw_offset))
    };
    let chunk_bytes = if objects.iter().any(|o| o.samples.is_some() && o.raw_bytes.is_none()) {
        0
    } else {
        objects.iter().filter_map(|o| o.raw_bytes).sum()
    };
    let first_samples = objects
        .iter()
        .find(|o| o.segments == 2)
        .and_then(|o| o.samples)
        .map(|n| samples_in_segment(n, chunk_bytes, data_len));
    // Continuous files are many equal segments; later ones carry no metadata
    // (a 28 byte lead-in and the same raw data). The multiplier is applied
    // only when the second segment's lead-in confirms that: one extra Range
    // read at the end of the first segment.
    let first_len = LEAD_IN.saturating_add(next_segment);
    let mut segments = 1u64;
    let mut segments_assumed = None;
    if next_segment != u64::MAX && data_len > 0 && size >= first_len.saturating_add(LEAD_IN) {
        let lead2 = r.read(first_len, LEAD_IN).await?;
        let same = lead2.len() == LEAD_IN as usize && &lead2[..4] == b"TDSm" && {
            let toc2 = u32::from_le_bytes(lead2[4..8].try_into().unwrap());
            let u64_at2 = |o: usize| {
                let a: [u8; 8] = lead2[o..o + 8].try_into().unwrap();
                if toc2 & TOC_BIG_ENDIAN != 0 {
                    u64::from_be_bytes(a)
                } else {
                    u64::from_le_bytes(a)
                }
            };
            toc2 & (TOC_META_DATA | TOC_NEW_OBJ_LIST) == 0
                && u64_at2(12).saturating_sub(u64_at2(20)) == data_len
        };
        if same {
            segments = 1 + (size - first_len) / (LEAD_IN + data_len);
        }
        segments_assumed = Some(same);
    }
    let samples_per_trace = first_samples
        .and_then(|n| n.checked_mul(segments))
        .and_then(|n| i64::try_from(n).ok());
    // The root `name` property is the file's own name, so it is the last resort.
    let text = |names: &[&str]| match find(&objects, names) {
        Some(Val::Str(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    };
    let instrument = text(&["Instrument", "Model", "SystemInfo"])
        .or_else(|| text(&["iDASVersion"]).map(|v| format!("iDAS {v}")))
        .or_else(|| text(&["name"]));

    let duration_s = match (samples_per_trace, sample_rate_hz) {
        (Some(n), Some(rate)) => Some(n as f64 / rate),
        _ => None,
    };
    let end_time = match (start_time, duration_s) {
        // A tiny rate in the file makes a duration past chrono's range.
        (Some(t), Some(d)) if d.is_finite() && (0.0..9e12).contains(&d) => {
            t.checked_add_signed(Duration::microseconds((d * 1e6).round() as i64))
        }
        _ => None,
    };

    let mut map = Map::new();
    for o in objects.iter().take(MAX_OBJECTS_IN_JSON) {
        let props: Map<String, Value> = o
            .props
            .iter()
            .map(|(n, v)| (n.clone(), v.to_json()))
            .collect();
        map.insert(o.path.clone(), Value::Object(props));
    }
    let mut json = Map::new();
    json.insert("objects".into(), Value::Object(map));
    if let Some(assumed) = segments_assumed {
        // false: more segments follow but were not confirmed equal, so only
        // the first one is counted.
        json.insert("segments_assumed".into(), json!(assumed));
    }
    if objects.len() > MAX_OBJECTS_IN_JSON {
        json.insert(
            "objects_omitted".into(),
            json!(objects.len() - MAX_OBJECTS_IN_JSON),
        );
    }

    Ok(Header {
        start_time,
        end_time,
        duration_s,
        sample_rate_hz,
        samples_per_trace,
        channel_count,
        channel_spacing_m,
        gauge_length_m,
        instrument,
        json: Some(Value::Object(json)),
    })
}
