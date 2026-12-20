//! HDF5 header reader: superblock, groups, attributes and dataset shapes read
//! through a block-caching `Storage` over Range reads; `read_sample` also reads
//! every n-th element of one dataset.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Utc};
use hdf5_reader::{Attribute, ByteOrder, Datatype, Hdf5File, SliceInfo, SliceInfoElem, Storage, StorageBuffer};
use serde_json::{json, Map, Value};

use super::{Header, Ranged, HEADER_MAX_BYTES};
use crate::error::{DriverError, Result};

const BLOCK: u64 = 64 * 1024;
const MAX_DEPTH: usize = 3;
const MAX_OBJECTS: usize = 200;
const MAX_ATTR_ELEMENTS: u64 = 64;
const MAX_ATTRS_PER_OBJECT: usize = 100;

/// The reader's error type is private; an I/O error converts into it.
fn fail<T>(msg: String) -> hdf5_reader::error::Result<T> {
    Err(std::io::Error::other(msg).into())
}

fn err(msg: impl Into<String>) -> DriverError {
    DriverError::Query(msg.into())
}

/// Serves the HDF5 reader from Range reads in aligned blocks. The reader is
/// synchronous, so this runs inside `spawn_blocking` and drives the async
/// `Ranged` with the runtime handle captured before spawning.
struct RangedStorage {
    r: Arc<dyn Ranged>,
    handle: tokio::runtime::Handle,
    blocks: Mutex<HashMap<u64, Arc<Vec<u8>>>>,
    fetched: AtomicU64,
    budget: u64,
    /// First storage failure. The reader or the walk may swallow an error and
    /// go on with cached blocks, so a set failure always fails the header.
    failure: Mutex<Option<DriverError>>,
}

impl RangedStorage {
    fn block(&self, index: u64) -> hdf5_reader::error::Result<Arc<Vec<u8>>> {
        self.fetch(index).or_else(|e| {
            let message = e.to_string();
            self.failure.lock().unwrap().get_or_insert(e);
            fail(message)
        })
    }

    fn fetch(&self, index: u64) -> Result<Arc<Vec<u8>>> {
        if let Some(b) = self.blocks.lock().unwrap().get(&index) {
            return Ok(b.clone());
        }
        let total = self.fetched.fetch_add(BLOCK, Ordering::SeqCst) + BLOCK;
        if total > self.budget {
            return Err(err(format!(
                "HDF5 header is larger than HEADER_MAX_BYTES ({HEADER_MAX_BYTES} bytes)"
            )));
        }
        let data = Arc::new(self.handle.block_on(self.r.read(index * BLOCK, BLOCK))?);
        self.blocks.lock().unwrap().insert(index, data.clone());
        Ok(data)
    }
}

impl Storage for RangedStorage {
    fn len(&self) -> u64 {
        self.r.size()
    }

    fn read_range(&self, offset: u64, len: usize) -> hdf5_reader::error::Result<StorageBuffer> {
        let end = match offset.checked_add(len as u64) {
            Some(e) if e <= self.r.size() => e,
            _ => {
                return fail(format!(
                    "read of {len} bytes at {offset} goes past the end of the object"
                ))
            }
        };
        // A large read (a chunk of data) goes in one request, uncached.
        if len as u64 > BLOCK {
            let fetch = || -> Result<Vec<u8>> {
                let total = self.fetched.fetch_add(len as u64, Ordering::SeqCst) + len as u64;
                if total > self.budget {
                    return Err(err(format!("HDF5 read is over its budget of {} bytes", self.budget)));
                }
                let data = self.handle.block_on(self.r.read(offset, len as u64))?;
                if data.len() != len {
                    return Err(err("object ended before its declared size"));
                }
                Ok(data)
            };
            return match fetch() {
                Ok(data) => Ok(StorageBuffer::from_vec(data)),
                Err(e) => {
                    let message = e.to_string();
                    self.failure.lock().unwrap().get_or_insert(e);
                    fail(message)
                }
            };
        }
        // `len` comes from the file: do not reserve it up front.
        let mut out = Vec::with_capacity(len.min(1 << 20));
        if len > 0 {
            for index in offset / BLOCK..=(end - 1) / BLOCK {
                let block = self.block(index)?;
                let start = index * BLOCK;
                let from = offset.max(start) - start;
                let to = end.min(start + BLOCK) - start;
                if to as usize > block.len() {
                    return fail("object ended before its declared size".into());
                }
                out.extend_from_slice(&block[from as usize..to as usize]);
            }
        }
        Ok(StorageBuffer::from_vec(out))
    }
}

/// Lower case, no spaces.
fn norm(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn decode_numbers(a: &Attribute, size: usize, f: impl Fn(&[u8]) -> Value) -> Vec<Value> {
    a.raw_data.chunks_exact(size).map(f).collect()
}

/// Attribute value as JSON: a scalar for a scalar attribute, else an array.
/// None for unsupported types or more than `MAX_ATTR_ELEMENTS` elements.
fn attribute_value(a: &Attribute) -> Option<Value> {
    let n = a.num_elements().ok()?;
    if n == 0 || n > MAX_ATTR_ELEMENTS {
        return None;
    }
    let mut items: Vec<Value> = match &a.datatype {
        Datatype::String { .. } => a
            .read_strings()
            .ok()?
            .into_iter()
            .map(Value::from)
            .collect(),
        Datatype::VarLen { .. } => a
            .decoded_strings
            .clone()?
            .into_iter()
            .map(Value::from)
            .collect(),
        Datatype::FloatingPoint { size, byte_order } => {
            let be = matches!(byte_order, ByteOrder::BigEndian);
            match size {
                4 => decode_numbers(a, 4, |b| {
                    let x: [u8; 4] = b.try_into().unwrap();
                    json!(if be {
                        f32::from_be_bytes(x)
                    } else {
                        f32::from_le_bytes(x)
                    })
                }),
                8 => decode_numbers(a, 8, |b| {
                    let x: [u8; 8] = b.try_into().unwrap();
                    json!(if be {
                        f64::from_be_bytes(x)
                    } else {
                        f64::from_le_bytes(x)
                    })
                }),
                _ => return None,
            }
        }
        Datatype::FixedPoint {
            size,
            signed,
            byte_order,
        } => {
            let be = matches!(byte_order, ByteOrder::BigEndian);
            let sz = *size as usize;
            if !matches!(sz, 1 | 2 | 4 | 8) {
                return None;
            }
            let signed = *signed;
            decode_numbers(a, sz, |b| {
                let mut buf = [0u8; 8];
                if be {
                    buf[8 - sz..].copy_from_slice(b);
                } else {
                    buf[..sz].copy_from_slice(b);
                }
                let u = if be {
                    u64::from_be_bytes(buf)
                } else {
                    u64::from_le_bytes(buf)
                };
                if signed {
                    let shift = 64 - 8 * sz as u32;
                    json!(((u << shift) as i64) >> shift)
                } else {
                    json!(u)
                }
            })
        }
        _ => return None,
    };
    if items.is_empty() {
        return None;
    }
    if a.shape.is_empty() && items.len() == 1 {
        Some(items.remove(0))
    } else {
        Some(Value::Array(items))
    }
}

fn dtype_name(t: &Datatype) -> String {
    match t {
        Datatype::FloatingPoint { size, .. } => format!("f{}", *size as u32 * 8),
        Datatype::FixedPoint { size, signed, .. } => {
            format!("{}{}", if *signed { "i" } else { "u" }, *size as u32 * 8)
        }
        Datatype::String { .. } | Datatype::VarLen { .. } => "string".into(),
        _ => "other".into(),
    }
}

struct Attr {
    name: String,
    value: Value,
}

struct Dset {
    shape: Vec<u64>,
}

/// Attributes in breadth-first order (root first) and dataset shapes.
struct Walk {
    attrs: Vec<Attr>,
    datasets: Vec<Dset>,
    json_attrs: Map<String, Value>,
    json_datasets: Map<String, Value>,
}

fn join(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

fn collect_attrs(walk: &mut Walk, path: &str, list: Vec<Attribute>) {
    let mut obj = Map::new();
    for a in list.iter().take(MAX_ATTRS_PER_OBJECT) {
        if let Some(v) = attribute_value(a) {
            obj.insert(a.name.clone(), v.clone());
            walk.attrs.push(Attr {
                name: a.name.clone(),
                value: v,
            });
        }
    }
    if !obj.is_empty() {
        walk.json_attrs.insert(path.to_string(), Value::Object(obj));
    }
}

fn walk_file(file: &Hdf5File) -> std::result::Result<Walk, String> {
    let mut walk = Walk {
        attrs: Vec::new(),
        datasets: Vec::new(),
        json_attrs: Map::new(),
        json_datasets: Map::new(),
    };
    let root = file.root_group().map_err(|e| e.to_string())?;
    collect_attrs(
        &mut walk,
        "/",
        root.attributes().map_err(|e| e.to_string())?,
    );
    let mut objects = 1;
    let mut queue = VecDeque::from([("/".to_string(), 0usize, root)]);
    while let Some((path, depth, group)) = queue.pop_front() {
        if depth >= MAX_DEPTH {
            continue;
        }
        let (groups, datasets) = group.members().map_err(|e| e.to_string())?;
        for g in groups {
            if objects >= MAX_OBJECTS {
                break;
            }
            objects += 1;
            let p = join(&path, g.name());
            collect_attrs(&mut walk, &p, g.attributes().map_err(|e| e.to_string())?);
            queue.push_back((p, depth + 1, g));
        }
        for d in datasets {
            if objects >= MAX_OBJECTS {
                break;
            }
            objects += 1;
            let p = join(&path, d.name());
            collect_attrs(&mut walk, &p, d.attributes());
            walk.json_datasets.insert(
                p,
                json!({"shape": d.shape(), "dtype": dtype_name(d.dtype())}),
            );
            walk.datasets.push(Dset {
                shape: d.shape().to_vec(),
            });
        }
    }
    Ok(walk)
}

/// The first name in `names` that exists wins (the list is in priority
/// order: Silixa files hold both PulseRate 16000 and OutputDataRate 1000);
/// among attributes of one name the first in root-first, breadth-first order.
fn find<'a>(walk: &'a Walk, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|w| {
        let w = norm(w);
        walk.attrs
            .iter()
            .find_map(|a| (norm(&a.name) == w).then_some(&a.value))
    })
}

fn first(v: &Value) -> &Value {
    v.as_array().and_then(|a| a.first()).unwrap_or(v)
}

fn as_f64(v: &Value) -> Option<f64> {
    first(v).as_f64().filter(|x| x.is_finite())
}

fn as_i64(v: &Value) -> Option<i64> {
    let v = first(v);
    v.as_i64()
        .or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
}

fn as_str(v: &Value) -> Option<&str> {
    first(v).as_str()
}

pub fn parse_time(v: &Value) -> Option<DateTime<Utc>> {
    let v = first(v);
    if let Some(s) = v.as_str() {
        let s = s.trim().trim_end_matches('\0');
        if let Ok(t) = DateTime::parse_from_rfc3339(s) {
            return Some(t.with_timezone(&Utc));
        }
        for f in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"] {
            if let Ok(t) = NaiveDateTime::parse_from_str(s.trim_end_matches('Z'), f) {
                return Some(Utc.from_utc_datetime(&t));
            }
        }
        return None;
    }
    let x = v.as_f64().filter(|x| x.is_finite() && *x > 0.0)?;
    // The unit from the magnitude: as seconds, 1e11 is already year 5138,
    // so larger numbers are ms, then µs, then ns.
    let micros = if x > 1e17 {
        x / 1e3
    } else if x > 1e14 {
        x
    } else if x > 1e11 {
        x * 1e3
    } else {
        x * 1e6
    };
    DateTime::from_timestamp_micros(micros as i64)
}

fn build_header(walk: Walk) -> Header {
    let f64_of = |names: &[&str]| find(&walk, names).and_then(as_f64);
    let sample_rate_hz = f64_of(&[
        "AcquisitionSampleRate",
        "OutputDataRate",
        "PulseRate",
        "SamplingFrequency",
        "SampleRate",
    ])
    .filter(|v| *v > 0.0);
    let channel_spacing_m = f64_of(&[
        "SpatialSamplingInterval",
        "SpatialResolution",
        "ChannelSpacing",
        "dx",
    ]);
    let gauge_length_m = f64_of(&["GaugeLength"]);

    let largest_2d = walk
        .datasets
        .iter()
        .filter(|d| d.shape.len() == 2)
        .max_by_key(|d| d.shape[0].saturating_mul(d.shape[1]))
        .map(|d| (d.shape[0] as i64, d.shape[1] as i64));
    let declared = find(&walk, &["NumberOfLoci", "NumberOfChannels", "nChannels"])
        .and_then(as_i64)
        .filter(|v| *v > 0);
    let (channel_count, samples_per_trace) = match (declared, largest_2d) {
        (Some(c), Some((a, b))) if c == a => (Some(c), Some(b)),
        (Some(c), Some((a, b))) if c == b => (Some(c), Some(a)),
        (Some(c), Some((a, b))) => (Some(c), Some(a.max(b))),
        (Some(c), None) => (Some(c), None),
        (None, Some((a, b))) => (Some(a.min(b)), Some(a.max(b))),
        (None, None) => (None, None),
    };

    let start_time = find(
        &walk,
        // PartStartTime is this file's start; MeasurementStartTime is the
        // acquisition's and pairs with no PartEndTime.
        &["PartStartTime", "MeasurementStartTime", "StartTime", "t0"],
    )
    .and_then(parse_time);
    let end_time = find(&walk, &["PartEndTime", "EndTime"])
        .and_then(parse_time)
        .or_else(|| {
            let (rate, n) = (sample_rate_hz?, samples_per_trace?);
            let nanos = (n as f64 / rate * 1e9).round();
            if !(0.0..9e18).contains(&nanos) {
                return None;
            }
            start_time?.checked_add_signed(Duration::nanoseconds(nanos as i64))
        });
    let duration_s = match (start_time, end_time) {
        (Some(s), Some(e)) => (e - s).num_nanoseconds().map(|n| n as f64 / 1e9),
        _ => None,
    };
    let instrument = find(
        &walk,
        &[
            "VendorCode",
            "InterrogatorModel",
            "ServiceCompanyName",
            "Instrument",
            "Model",
            "SystemInfo",
        ],
    )
    .and_then(as_str)
    .map(|s| s.trim_end_matches('\0').trim().to_string())
    .filter(|s| !s.is_empty());

    Header {
        start_time,
        end_time,
        duration_s,
        sample_rate_hz,
        samples_per_trace,
        channel_count,
        channel_spacing_m,
        gauge_length_m,
        instrument,
        json: Some(json!({
            "attributes": walk.json_attrs,
            "datasets": walk.json_datasets,
        })),
    }
}

/// Bytes a sample of a dataset reads at most.
pub const SAMPLE_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// Every `steps[axis]`-th element of a dataset, axis by axis.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    /// The dataset read.
    pub dataset: String,
    pub shape: Vec<u64>,
    pub dtype: String,
    /// The first sample read (a time window starts past 0).
    pub first: u64,
    /// The first channel read (a slice may start past 0).
    pub first_channel: u64,
    /// The step taken on each axis (0: samples, 1: channels).
    pub steps: Vec<u64>,
    /// The elements read on each axis.
    pub counts: Vec<usize>,
    /// Row-major.
    pub values: Vec<f64>,
    /// The values came as 32-bit floats: written back with that precision.
    pub float32: bool,
    /// When sample 0 was taken, and the rate of the samples, from the
    /// file's attributes.
    pub start_time: Option<DateTime<Utc>>,
    pub rate_hz: Option<f64>,
}

/// The step on each axis that keeps a dataset of `shape` within `points`
/// elements: a few channels are all kept and the samples thinned; many
/// channels are thinned with the samples.
pub fn sample_steps(shape: &[u64], points: usize) -> Vec<u64> {
    let points = points.max(1) as u64;
    let count = |n: u64, s: u64| n.div_ceil(s.max(1));
    match shape {
        [] => vec![],
        [n] => vec![count(*n, points).max(1)],
        [n0, n1] => {
            let total = n0.saturating_mul(*n1);
            if total <= points {
                return vec![1, 1];
            }
            let (mut s0, s1) = if *n1 <= 64 {
                (total.div_ceil(points), 1)
            } else {
                let s = ((total as f64 / points as f64).sqrt().ceil() as u64).max(1);
                (s, s)
            };
            while count(*n0, s0) * count(*n1, s1) > points {
                s0 += 1;
            }
            vec![s0.max(1), s1]
        }
        _ => vec![],
    }
}

fn numbers<T: hdf5_reader::H5Type + Copy>(
    d: &hdf5_reader::Dataset,
    selection: Option<&SliceInfo>,
    f: impl Fn(T) -> f64,
) -> std::result::Result<(Vec<usize>, Vec<f64>), String> {
    let array = match selection {
        Some(s) => d.read_slice::<T>(s),
        None => d.read_array::<T>(),
    }
    .map_err(|e| e.to_string())?;
    Ok((array.shape().to_vec(), array.iter().map(|v| f(*v)).collect()))
}

/// The start time and sample rate the attributes nearest `dataset` give:
/// its own, then each group's above it (`start_time`, `sampling_rate_hz`…).
pub fn nearest_timing(attrs: &Map<String, Value>, dataset: &str) -> (Option<DateTime<Utc>>, Option<f64>) {
    let key = |n: &str| n.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let mut paths = vec![dataset.to_string()];
    let mut p = dataset;
    while let Some(i) = p.rfind('/') {
        p = &p[..i];
        paths.push(if p.is_empty() { "/".to_string() } else { p.to_string() });
        if p.is_empty() {
            break;
        }
    }
    let (mut start, mut rate) = (None, None);
    for path in paths {
        let Some(Value::Object(map)) = attrs.get(&path) else { continue };
        for (name, value) in map {
            match key(name).as_str() {
                "starttime" | "t0" if start.is_none() => start = parse_time(value),
                "samplingratehz" | "sampleratehz" | "samplingrate" | "samplerate" | "samplingfrequency" if rate.is_none() => {
                    rate = as_f64(value).filter(|v| *v > 0.0)
                }
                _ => {}
            }
        }
        if start.is_some() && rate.is_some() {
            break;
        }
    }
    (start, rate)
}

/// The samples `[first, end)` of `count` taken from `start` at `rate` that
/// fall between `from` and `to` (either open).
pub fn window(
    count: u64,
    start: DateTime<Utc>,
    rate: f64,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
) -> (u64, u64) {
    let index = |t: DateTime<Utc>| (t - start).num_microseconds().unwrap_or(i64::MAX) as f64 * rate / 1e6;
    let first = from.map(|t| index(t).ceil().max(0.0) as u64).unwrap_or(0).min(count);
    let end = to.map(|t| (index(t).floor() + 1.0).max(0.0) as u64).unwrap_or(count).min(count);
    (first, end.max(first))
}

/// How one axis of a slice is chosen: by index (`start:end:step`, `end`
/// excluded) or, on axis 0, by UTC time (`from : to : step`, both included).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AxisSpec {
    Index { start: u64, end: Option<u64>, step: u64 },
    Time { from: Option<DateTime<Utc>>, to: Option<DateTime<Utc>>, step: u64 },
}

impl AxisSpec {
    /// The whole axis.
    pub const ALL: AxisSpec = AxisSpec::Index { start: 0, end: None, step: 1 };
}

/// An axis as written: empty or `:` for all of it; `5` for one index;
/// `start:end[:step]` (either end may be left out); or two UTC times and
/// an optional step, apart by ` : ` or `/`
/// (`2024-04-07 03:00:13 : 2024-04-07 03:00:14`).
pub fn parse_axis(text: &str) -> std::result::Result<AxisSpec, String> {
    let t = text.trim();
    if t.is_empty() || t == ":" {
        return Ok(AxisSpec::ALL);
    }
    let step_of = |s: Option<&str>| -> std::result::Result<u64, String> {
        match s.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(1),
            Some(s) => s.parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(|| format!("'{s}' is not a step (a whole number from 1)")),
        }
    };
    // A date (YYYY-…) makes it a time range.
    if t.len() >= 5 && t.as_bytes()[4] == b'-' || t.starts_with(" :") || t.starts_with(": ") {
        // Padded, so a range open at either end still splits in two.
        let padded = format!(" {t} ");
        let parts: Vec<&str> = if t.contains('/') { t.split('/').collect() } else { padded.split(" : ").collect() };
        if !(2..=3).contains(&parts.len()) {
            return Err(format!("'{t}': write a time range as 'from : to' or 'from : to : step' (UTC)"));
        }
        let time = |s: &str| -> std::result::Result<Option<DateTime<Utc>>, String> {
            let s = s.trim().trim_start_matches(':').trim_end_matches(':').trim();
            if s.is_empty() {
                return Ok(None);
            }
            parse_time(&Value::String(s.to_string()))
                .map(Some)
                .ok_or_else(|| format!("'{s}' is not a time: write 'YYYY-MM-DD hh:mm:ss[.ffffff]' (UTC)"))
        };
        return Ok(AxisSpec::Time { from: time(parts[0])?, to: time(parts[1])?, step: step_of(parts.get(2).copied())? });
    }
    let number = |s: &str| -> std::result::Result<Option<u64>, String> {
        let s = s.trim();
        if s.is_empty() {
            return Ok(None);
        }
        s.parse::<u64>().map(Some).map_err(|_| format!("'{s}' is not an index (a whole number from 0)"))
    };
    let parts: Vec<&str> = t.split(':').collect();
    match parts.as_slice() {
        [one] => {
            let i = number(one)?.ok_or_else(|| format!("'{t}' is not an index"))?;
            Ok(AxisSpec::Index { start: i, end: Some(i + 1), step: 1 })
        }
        [a, b] => Ok(AxisSpec::Index { start: number(a)?.unwrap_or(0), end: number(b)?, step: 1 }),
        [a, b, c] => Ok(AxisSpec::Index { start: number(a)?.unwrap_or(0), end: number(b)?, step: step_of(Some(c))? }),
        _ => Err(format!("'{t}': write an axis as start:end or start:end:step")),
    }
}

/// What to read of a dataset.
#[derive(Debug, Clone, PartialEq)]
pub enum Selection {
    /// Every n-th value, `points` at most, between two times when given.
    Thin { points: usize, from: Option<DateTime<Utc>>, to: Option<DateTime<Utc>> },
    /// Exactly these ranges, refused over `limit` values.
    Slice { axis0: AxisSpec, axis1: AxisSpec, limit: usize },
}

/// Reads every `steps`-th element of `dataset` (the largest numeric one
/// when empty), `points` at most, with the time of sample 0 and the rate;
/// with `from` or `to`, only the samples between them.
pub async fn read_sample(
    r: Arc<dyn Ranged>,
    dataset: &str,
    points: usize,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
) -> Result<Sample> {
    read_selection(r, dataset, Selection::Thin { points, from, to }).await
}

/// `count` elements from `start` to `end` (excluded) every `step`.
fn taken(start: u64, end: u64, step: u64) -> u64 {
    if end <= start {
        0
    } else {
        (end - start).div_ceil(step.max(1))
    }
}

/// Reads `selection` of `dataset` (the largest numeric one when empty).
pub async fn read_selection(r: Arc<dyn Ranged>, dataset: &str, selection: Selection) -> Result<Sample> {
    let storage = Arc::new(RangedStorage {
        r,
        handle: tokio::runtime::Handle::current(),
        blocks: Mutex::new(HashMap::new()),
        fetched: AtomicU64::new(0),
        budget: SAMPLE_MAX_BYTES,
        failure: Mutex::new(None),
    });
    let dataset = dataset.to_string();
    tokio::task::spawn_blocking(move || {
        let read = (|| -> std::result::Result<Sample, String> {
            let function = match selection {
                Selection::Thin { .. } => "h5_sample",
                Selection::Slice { .. } => "h5_slice",
            };
            let file = Hdf5File::from_storage(storage.clone()).map_err(|e| e.to_string())?;
            let walk = walk_file(&file)?;
            let name = if dataset.is_empty() {
                walk.json_datasets
                    .iter()
                    .filter(|(_, d)| {
                        let t = d["dtype"].as_str().unwrap_or_default();
                        t.starts_with('f') || t.starts_with('i') || t.starts_with('u')
                    })
                    .max_by_key(|(_, d)| {
                        d["shape"].as_array().map(|s| s.iter().filter_map(|n| n.as_u64()).product::<u64>()).unwrap_or(0)
                    })
                    .map(|(p, _)| p.clone())
                    .ok_or("the file holds no numeric dataset")?
            } else if dataset.starts_with('/') {
                dataset.clone()
            } else {
                format!("/{dataset}")
            };
            let d = file.dataset(&name).map_err(|e| format!("{name}: {e}"))?;
            let shape = d.shape().to_vec();
            if shape.len() > 2 {
                return Err(format!("{name} has {} dimensions: {function} reads 1 or 2", shape.len()));
            }
            // The dataset's own attributes first, then its groups' up to the
            // root (`start_time`, `sampling_rate_hz`…); then the file's.
            let (near_start, near_rate) = nearest_timing(&walk.json_attrs, &name);
            let header = build_header(walk);
            let start_time = near_start.or(header.start_time);
            let rate_hz = near_rate.or(header.sample_rate_hz);
            let by_time = |n: u64, from, to| match (start_time, rate_hz) {
                (Some(t0), Some(rate)) => Ok(window(n, t0, rate, from, to)),
                _ => Err(format!(
                    "{name}: the file gives no start time and sample rate (start_time, sampling_rate_hz), so it cannot be read by time"
                )),
            };
            let dtype = dtype_name(d.dtype());
            let empty = |first: u64, first_channel: u64| Sample {
                dataset: name.clone(),
                dtype: dtype.clone(),
                shape: shape.clone(),
                first,
                first_channel,
                steps: vec![],
                counts: vec![0],
                values: vec![],
                float32: false,
                start_time,
                rate_hz,
            };
            // Each axis's (start, end excluded, step).
            let ranges: Vec<(u64, u64, u64)> = match &selection {
                Selection::Thin { points, from, to } => {
                    let (first, end) = match (from.is_some() || to.is_some(), shape.first()) {
                        (false, _) => (0, shape.first().copied().unwrap_or(0)),
                        (true, None) => return Err(format!("{name} is a single value: it has no time to filter on")),
                        (true, Some(n)) => by_time(*n, *from, *to)?,
                    };
                    if !shape.is_empty() && end <= first {
                        return Ok(empty(first, 0));
                    }
                    let mut window_shape = shape.clone();
                    if let Some(n0) = window_shape.first_mut() {
                        *n0 = end - first;
                    }
                    let steps = sample_steps(&window_shape, *points);
                    shape
                        .iter()
                        .zip(&steps)
                        .enumerate()
                        .map(|(axis, (n, s))| if axis == 0 { (first, end, *s) } else { (0, *n, *s) })
                        .collect()
                }
                Selection::Slice { axis0, axis1, limit } => {
                    if shape.is_empty() {
                        return Err(format!("{name} is a single value: there is nothing to slice"));
                    }
                    if shape.len() == 1 && *axis1 != AxisSpec::ALL {
                        return Err(format!("{name} has one dimension: give h5_slice one axis"));
                    }
                    let mut ranges = Vec::new();
                    for (axis, spec) in [axis0, axis1].into_iter().enumerate().take(shape.len()) {
                        let n = shape[axis];
                        ranges.push(match spec {
                            AxisSpec::Index { start, end, step } => {
                                let end = end.unwrap_or(n).min(n);
                                ((*start).min(end), end, *step)
                            }
                            AxisSpec::Time { from, to, step } => {
                                if axis > 0 {
                                    return Err(format!("{name}: axis 1 (channels) has no time; slice it by index"));
                                }
                                let (a, b) = by_time(n, *from, *to)?;
                                (a, b, *step)
                            }
                        });
                    }
                    let total: u64 = ranges.iter().map(|(a, b, s)| taken(*a, *b, *s)).product();
                    if total > *limit as u64 {
                        let written: Vec<String> = ranges.iter().map(|(a, b, s)| format!("{a}:{b}:{s}")).collect();
                        return Err(format!(
                            "{name}[{}] is {total} values; h5_slice returns {limit} at most: narrow the slice or take a step",
                            written.join(", ")
                        ));
                    }
                    if total == 0 {
                        return Ok(empty(ranges[0].0, ranges.get(1).map(|r| r.0).unwrap_or(0)));
                    }
                    ranges
                }
            };
            let first = ranges.first().map(|r| r.0).unwrap_or(0);
            let first_channel = ranges.get(1).map(|r| r.0).unwrap_or(0);
            let steps: Vec<u64> = ranges.iter().map(|r| r.2).collect();
            let info = (!shape.is_empty()).then(|| SliceInfo {
                selections: ranges
                    .iter()
                    .map(|(a, b, s)| SliceInfoElem::Slice { start: *a, end: *b, step: *s })
                    .collect(),
            });
            let sel = info.as_ref();
            let (counts, values) = match d.dtype() {
                Datatype::FloatingPoint { size: 4, .. } => numbers::<f32>(&d, sel, |v| v as f64),
                Datatype::FloatingPoint { size: 8, .. } => numbers::<f64>(&d, sel, |v| v),
                Datatype::FixedPoint { size: 1, signed: true, .. } => numbers::<i8>(&d, sel, |v| v as f64),
                Datatype::FixedPoint { size: 1, signed: false, .. } => numbers::<u8>(&d, sel, |v| v as f64),
                Datatype::FixedPoint { size: 2, signed: true, .. } => numbers::<i16>(&d, sel, |v| v as f64),
                Datatype::FixedPoint { size: 2, signed: false, .. } => numbers::<u16>(&d, sel, |v| v as f64),
                Datatype::FixedPoint { size: 4, signed: true, .. } => numbers::<i32>(&d, sel, |v| v as f64),
                Datatype::FixedPoint { size: 4, signed: false, .. } => numbers::<u32>(&d, sel, |v| v as f64),
                Datatype::FixedPoint { size: 8, signed: true, .. } => numbers::<i64>(&d, sel, |v| v as f64),
                Datatype::FixedPoint { size: 8, signed: false, .. } => numbers::<u64>(&d, sel, |v| v as f64),
                _ => Err(format!("{name} holds {dtype}: {function} reads numbers")),
            }?;
            let float32 = matches!(d.dtype(), Datatype::FloatingPoint { size: 4, .. });
            Ok(Sample {
                dataset: name.clone(),
                shape: shape.clone(),
                dtype: dtype.clone(),
                first,
                first_channel,
                steps,
                counts,
                values,
                float32,
                start_time,
                rate_hz,
            })
        })()
        .map_err(|e| err(format!("HDF5: {e}")));
        if let Some(e) = storage.failure.lock().unwrap().take() {
            return Err(match e {
                DriverError::Query(m) => err(format!("HDF5: {m}")),
                other => other,
            });
        }
        read
    })
    .await
    .map_err(|e| err(format!("HDF5 reader task failed: {e}")))?
}

pub async fn read_header(r: Arc<dyn Ranged>) -> Result<Header> {
    read_header_with_budget(r, HEADER_MAX_BYTES).await
}

pub(super) async fn read_header_with_budget(r: Arc<dyn Ranged>, budget: u64) -> Result<Header> {
    let storage = Arc::new(RangedStorage {
        r,
        handle: tokio::runtime::Handle::current(),
        blocks: Mutex::new(HashMap::new()),
        fetched: AtomicU64::new(0),
        budget,
        failure: Mutex::new(None),
    });
    tokio::task::spawn_blocking(move || {
        let walk = Hdf5File::from_storage(storage.clone())
            .map_err(|e| e.to_string())
            .and_then(|file| walk_file(&file))
            .map_err(|e| err(format!("HDF5: {e}")));
        // A storage failure wins over what the reader made of it: a failed
        // Range read stays a connection error, which is retried.
        if let Some(e) = storage.failure.lock().unwrap().take() {
            return Err(match e {
                DriverError::Query(m) => err(format!("HDF5: {m}")),
                other => other,
            });
        }
        Ok(build_header(walk?))
    })
    .await
    .map_err(|e| err(format!("HDF5 reader task failed: {e}")))?
}
