//! HDF5 header reader: superblock, groups, attributes and dataset shapes read
//! through a block-caching `Storage` over Range reads. Dataset data is never read.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Utc};
use hdf5_reader::{Attribute, ByteOrder, Datatype, Hdf5File, Storage, StorageBuffer};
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

pub(super) fn parse_time(v: &Value) -> Option<DateTime<Utc>> {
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
