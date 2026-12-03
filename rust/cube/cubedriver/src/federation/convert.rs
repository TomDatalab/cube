//! Driver rows (`serde_json::Value` cells) to Arrow record batches and back.
//!
//! Values render exactly as the Postgres driver does (see
//! `postgres/decode.rs`): `Int64`/`UInt64` and decimals are strings, smaller
//! integers and floats are JSON numbers, timestamps use `format_timestamp`.

use std::sync::Arc;

use chrono::{DateTime, NaiveDate, NaiveDateTime};
use datafusion::arrow::array::{
    Array, ArrayRef, BooleanArray, BooleanBuilder, Date32Array, Date32Builder, Decimal128Array,
    Decimal128Builder, Float32Array, Float64Array, Float64Builder, Int16Array, Int32Array,
    Int32Builder, Int64Array, Int64Builder, Int8Array, StringArray, StringBuilder,
    TimestampMicrosecondArray, TimestampMicrosecondBuilder, UInt16Array, UInt32Array, UInt64Array,
    UInt8Array,
};
use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef, TimeUnit};
use datafusion::arrow::record_batch::{RecordBatch, RecordBatchOptions};
use serde_json::Value;

use crate::error::{DriverError, Result};
use crate::postgres::decode::{float, format_timestamp};
use crate::types::{Column, GenericType, Row};

/// Microseconds between 1970-01-01 (Arrow) and 2000-01-01 (Postgres epoch).
const PG_EPOCH_OFFSET_MICROS: i64 = 946_684_800_000_000;

/// Arrow type a driver generic type is read as.
pub fn arrow_type(generic: &GenericType) -> DataType {
    match generic {
        GenericType::Int => DataType::Int32,
        GenericType::Bigint => DataType::Int64,
        GenericType::Double | GenericType::Float => DataType::Float64,
        GenericType::Boolean => DataType::Boolean,
        GenericType::Date => DataType::Date32,
        GenericType::Timestamp => DataType::Timestamp(TimeUnit::Microsecond, None),
        GenericType::Decimal(Some((p, s))) if *p <= 38 && *s <= *p => {
            DataType::Decimal128(*p as u8, *s as i8)
        }
        GenericType::Decimal(_) => DataType::Float64,
        GenericType::Text
        | GenericType::String
        | GenericType::HllPostgres
        | GenericType::Other(_) => DataType::Utf8,
    }
}

/// Generic driver type of an Arrow type (for result columns).
pub fn generic_type(dt: &DataType) -> GenericType {
    match dt {
        DataType::Int8 | DataType::Int16 | DataType::Int32 | DataType::UInt8 | DataType::UInt16 => {
            GenericType::Int
        }
        DataType::UInt32 | DataType::Int64 | DataType::UInt64 => GenericType::Bigint,
        DataType::Float32 | DataType::Float64 => GenericType::Double,
        DataType::Boolean => GenericType::Boolean,
        DataType::Date32 => GenericType::Date,
        DataType::Timestamp(..) => GenericType::Timestamp,
        DataType::Decimal128(p, s) => GenericType::Decimal(Some((*p as u32, (*s).max(0) as u32))),
        _ => GenericType::Text,
    }
}

/// Schema (all columns nullable) for driver columns.
pub fn schema_for(columns: &[Column]) -> SchemaRef {
    Arc::new(Schema::new(
        columns
            .iter()
            .map(|c| Field::new(&c.name, arrow_type(&c.type_), true))
            .collect::<Vec<_>>(),
    ))
}

fn bad(column: &str, value: &Value, want: &str) -> DriverError {
    DriverError::TypeDetection(format!("column \"{column}\": cannot read {value} as {want}"))
}

fn as_i64(v: &Value) -> Option<i64> {
    let whole = |f: f64| (f.is_finite() && f.fract() == 0.0 && f.abs() < 9.2e18).then_some(f as i64);
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().and_then(whole)),
        Value::String(s) => {
            let s = s.trim();
            s.parse::<i64>()
                .ok()
                .or_else(|| s.parse::<f64>().ok().and_then(whole))
        }
        _ => None,
    }
}

fn as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => match s.trim() {
            "NaN" => Some(f64::NAN),
            "Infinity" | "inf" => Some(f64::INFINITY),
            "-Infinity" | "-inf" => Some(f64::NEG_INFINITY),
            t => t.parse().ok(),
        },
        _ => None,
    }
}

fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => match n.as_i64() {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "t" | "1" => Some(true),
            "false" | "f" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Parses a decimal literal (optionally with exponent) to an unscaled integer
/// at `scale`, rounding half away from zero, within `precision` digits.
fn parse_decimal(text: &str, precision: u8, scale: i8) -> Option<i128> {
    let t = text.trim();
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let (mant, exp) = match t.find(['e', 'E']) {
        Some(i) => (&t[..i], t[i + 1..].parse::<i32>().ok()?),
        None => (t, 0),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    if (int.is_empty() && frac.is_empty())
        || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    // unscaled = digits * 10^(exp - frac.len() + scale)
    let shift = exp - frac.len() as i32 + scale as i32;
    let mut n: i128 = format!("{int}{frac}").parse().ok()?;
    if shift >= 0 {
        n = n.checked_mul(10i128.checked_pow(shift as u32)?)?;
    } else {
        match 10i128.checked_pow((-shift) as u32) {
            Some(div) => {
                let (q, r) = (n / div, n % div);
                n = if r * 2 >= div { q + 1 } else { q };
            }
            None => n = 0,
        }
    }
    if n >= 10i128.pow(precision as u32) {
        return None;
    }
    Some(if neg { -n } else { n })
}

fn as_decimal(v: &Value, p: u8, s: i8) -> Option<i128> {
    match v {
        Value::Number(n) => parse_decimal(&n.to_string(), p, s),
        Value::String(t) => parse_decimal(t, p, s),
        _ => None,
    }
}

/// UTC-naive timestamp; an input with an offset is converted to UTC.
fn parse_timestamp(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc());
    }
    for f in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, f) {
            return Some(dt);
        }
    }
    for f in ["%Y-%m-%d %H:%M:%S%.f%#z", "%Y-%m-%d %H:%M:%S%.f %#z"] {
        if let Ok(dt) = DateTime::parse_from_str(s, f) {
            return Some(dt.naive_utc());
        }
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
}

fn parse_date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()
        .or_else(|| parse_timestamp(s).map(|dt| dt.date()))
}

fn days_since_unix_epoch(d: NaiveDate) -> i32 {
    (d - NaiveDate::from_ymd_opt(1970, 1, 1).expect("epoch")).num_days() as i32
}

/// Builds a record batch of `schema` from driver rows.
pub fn to_batch(schema: SchemaRef, rows: &[Row]) -> Result<RecordBatch> {
    let mut arrays: Vec<ArrayRef> = Vec::with_capacity(schema.fields().len());
    for (i, field) in schema.fields().iter().enumerate() {
        let name = field.name().as_str();
        let mut cells: Vec<&Value> = Vec::with_capacity(rows.len());
        for r in rows {
            cells.push(r.get(i).ok_or_else(|| {
                DriverError::TypeDetection(format!("column \"{name}\": row has no value at {i}"))
            })?);
        }
        macro_rules! build {
            ($b:expr, $want:expr, $conv:expr) => {{
                let mut b = $b;
                for v in &cells {
                    if v.is_null() {
                        b.append_null();
                    } else {
                        match $conv(*v) {
                            Some(x) => b.append_value(x),
                            None => return Err(bad(name, v, $want)),
                        }
                    }
                }
                Arc::new(b.finish()) as ArrayRef
            }};
        }
        let array: ArrayRef = match field.data_type() {
            DataType::Int32 => build!(Int32Builder::new(), "Int32", |v: &Value| as_i64(v)
                .and_then(|n| i32::try_from(n).ok())),
            DataType::Int64 => build!(Int64Builder::new(), "Int64", as_i64),
            DataType::Float64 => build!(Float64Builder::new(), "Float64", as_f64),
            DataType::Boolean => build!(BooleanBuilder::new(), "Boolean", as_bool),
            DataType::Date32 => build!(Date32Builder::new(), "Date32", |v: &Value| v
                .as_str()
                .and_then(parse_date)
                .map(days_since_unix_epoch)),
            DataType::Timestamp(TimeUnit::Microsecond, None) => build!(
                TimestampMicrosecondBuilder::new(),
                "Timestamp",
                |v: &Value| v
                    .as_str()
                    .and_then(parse_timestamp)
                    .map(|dt| dt.and_utc().timestamp_micros())
            ),
            DataType::Decimal128(p, s) => {
                let (p, s) = (*p, *s);
                let b = Decimal128Builder::new()
                    .with_precision_and_scale(p, s)
                    .map_err(|e| DriverError::TypeDetection(format!("column \"{name}\": {e}")))?;
                build!(b, "Decimal", |v: &Value| as_decimal(v, p, s))
            }
            DataType::Utf8 => build!(StringBuilder::new(), "Utf8", |v: &Value| Some(match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })),
            other => {
                return Err(DriverError::TypeDetection(format!(
                    "column \"{name}\": unsupported Arrow type {other}"
                )))
            }
        };
        arrays.push(array);
    }
    let opts = RecordBatchOptions::new().with_row_count(Some(rows.len()));
    RecordBatch::try_new_with_options(schema, arrays, &opts)
        .map_err(|e| DriverError::TypeDetection(e.to_string()))
}

fn render(array: &dyn Array, row: usize) -> Result<Value> {
    if array.is_null(row) {
        return Ok(Value::Null);
    }
    macro_rules! get {
        ($t:ty) => {
            array
                .as_any()
                .downcast_ref::<$t>()
                .expect("array matches its data type")
                .value(row)
        };
    }
    Ok(match array.data_type() {
        DataType::Int8 => Value::from(get!(Int8Array)),
        DataType::Int16 => Value::from(get!(Int16Array)),
        DataType::Int32 => Value::from(get!(Int32Array)),
        DataType::UInt8 => Value::from(get!(UInt8Array)),
        DataType::UInt16 => Value::from(get!(UInt16Array)),
        DataType::UInt32 => Value::from(get!(UInt32Array)),
        DataType::Int64 => Value::String(get!(Int64Array).to_string()),
        DataType::UInt64 => Value::String(get!(UInt64Array).to_string()),
        DataType::Float32 => float(get!(Float32Array) as f64),
        DataType::Float64 => float(get!(Float64Array)),
        DataType::Boolean => Value::Bool(get!(BooleanArray)),
        DataType::Utf8 => Value::String(get!(StringArray).to_string()),
        DataType::Decimal128(..) => Value::String(
            array
                .as_any()
                .downcast_ref::<Decimal128Array>()
                .expect("decimal array")
                .value_as_string(row),
        ),
        DataType::Date32 => {
            let days = get!(Date32Array);
            let d = NaiveDate::from_ymd_opt(1970, 1, 1)
                .and_then(|e| e.checked_add_signed(chrono::Duration::days(days as i64)))
                .ok_or_else(|| DriverError::TypeDetection(format!("date out of range: {days}")))?;
            Value::String(d.format("%Y-%m-%d").to_string())
        }
        DataType::Timestamp(TimeUnit::Microsecond, _) => {
            let micros = get!(TimestampMicrosecondArray);
            Value::String(format_timestamp(micros.saturating_sub(PG_EPOCH_OFFSET_MICROS)))
        }
        other => {
            return Err(DriverError::TypeDetection(format!(
                "unsupported Arrow type in result: {other}"
            )))
        }
    })
}

/// A result column as [`render`] reads it:
/// - a timestamp becomes microseconds without zone, at its wall time in its
///   own zone (`AT TIME ZONE 'America/Sao_Paulo'` gives Sao Paulo's clock, as
///   Postgres' `timestamptz AT TIME ZONE` does; a `timestamptz` is in UTC,
///   the Postgres driver's session zone);
/// - `Utf8View`/`LargeUtf8`, and any type without a rendering, become text.
pub fn normalize_column(array: &ArrayRef) -> Result<ArrayRef> {
    use datafusion::arrow::compute::cast;
    let fail = |e: datafusion::arrow::error::ArrowError| DriverError::TypeDetection(e.to_string());
    match array.data_type() {
        DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64
        | DataType::Float32
        | DataType::Float64
        | DataType::Boolean
        | DataType::Utf8
        | DataType::Decimal128(..)
        | DataType::Date32
        | DataType::Timestamp(TimeUnit::Microsecond, None) => Ok(array.clone()),
        DataType::Null => cast(array, &DataType::Utf8).map_err(fail),
        DataType::Timestamp(_, tz) => {
            let tz = tz.clone();
            let micros = cast(array, &DataType::Timestamp(TimeUnit::Microsecond, tz.clone()))
                .map_err(fail)?;
            let micros = micros
                .as_any()
                .downcast_ref::<TimestampMicrosecondArray>()
                .expect("microsecond timestamps");
            let Some(tz) = tz else {
                return Ok(Arc::new(micros.clone()));
            };
            let zone: datafusion::arrow::array::timezone::Tz = tz
                .parse()
                .map_err(|e: datafusion::arrow::error::ArrowError| {
                    DriverError::TypeDetection(e.to_string())
                })?;
            let local = micros.unary_opt::<_, datafusion::arrow::datatypes::TimestampMicrosecondType>(
                |utc| {
                    use chrono::{Offset, TimeZone};
                    let at = DateTime::from_timestamp_micros(utc)?.naive_utc();
                    let offset = zone.offset_from_utc_datetime(&at).fix().local_minus_utc();
                    utc.checked_add(offset as i64 * 1_000_000)
                },
            );
            Ok(Arc::new(local))
        }
        DataType::Date64 => cast(array, &DataType::Timestamp(TimeUnit::Microsecond, None))
            .map_err(fail),
        _ => cast(array, &DataType::Utf8).map_err(fail),
    }
}

/// [`normalize_column`] over a batch.
pub fn normalize(batch: &RecordBatch) -> Result<RecordBatch> {
    let columns = batch
        .columns()
        .iter()
        .map(normalize_column)
        .collect::<Result<Vec<_>>>()?;
    let fields: Vec<Field> = batch
        .schema()
        .fields()
        .iter()
        .zip(&columns)
        .map(|(f, c)| Field::new(f.name(), c.data_type().clone(), true))
        .collect();
    let opts = RecordBatchOptions::new().with_row_count(Some(batch.num_rows()));
    RecordBatch::try_new_with_options(Arc::new(Schema::new(fields)), columns, &opts)
        .map_err(|e| DriverError::TypeDetection(e.to_string()))
}

/// [`to_rows`] of query results of `schema`, normalized; the columns come
/// from `schema` when there is no batch.
pub fn result_rows(schema: SchemaRef, batches: &[RecordBatch]) -> Result<(Vec<Column>, Vec<Row>)> {
    let batches = if batches.is_empty() {
        vec![normalize(&RecordBatch::new_empty(schema))?]
    } else {
        batches.iter().map(normalize).collect::<Result<Vec<_>>>()?
    };
    to_rows(&batches)
}

/// Renders batches as driver columns and rows (as the Postgres driver does).
pub fn to_rows(batches: &[RecordBatch]) -> Result<(Vec<Column>, Vec<Row>)> {
    let Some(first) = batches.first() else {
        return Ok((vec![], vec![]));
    };
    let columns = first
        .schema()
        .fields()
        .iter()
        .map(|f| Column::new(f.name().clone(), generic_type(f.data_type())))
        .collect();
    let mut rows = Vec::new();
    for batch in batches {
        for r in 0..batch.num_rows() {
            rows.push(
                batch
                    .columns()
                    .iter()
                    .map(|c| render(c.as_ref(), r))
                    .collect::<Result<Row>>()?,
            );
        }
    }
    Ok((columns, rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema(fields: Vec<(&str, GenericType)>) -> SchemaRef {
        schema_for(
            &fields
                .into_iter()
                .map(|(n, t)| Column::new(n, t))
                .collect::<Vec<_>>(),
        )
    }

    fn utc_micros(s: &str) -> i64 {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f")
            .unwrap()
            .and_utc()
            .timestamp_micros()
    }

    #[test]
    fn generic_types_map_to_arrow() {
        use GenericType::*;
        assert_eq!(arrow_type(&Int), DataType::Int32);
        assert_eq!(arrow_type(&Bigint), DataType::Int64);
        assert_eq!(arrow_type(&Double), DataType::Float64);
        assert_eq!(arrow_type(&Float), DataType::Float64);
        assert_eq!(arrow_type(&Boolean), DataType::Boolean);
        assert_eq!(arrow_type(&Date), DataType::Date32);
        assert_eq!(
            arrow_type(&Timestamp),
            DataType::Timestamp(TimeUnit::Microsecond, None)
        );
        assert_eq!(arrow_type(&Decimal(Some((10, 2)))), DataType::Decimal128(10, 2));
        assert_eq!(arrow_type(&Decimal(Some((38, 0)))), DataType::Decimal128(38, 0));
        assert_eq!(arrow_type(&Decimal(Some((40, 2)))), DataType::Float64);
        assert_eq!(arrow_type(&Decimal(None)), DataType::Float64);
        for t in [Text, String, HllPostgres, Other("jsonb".into())] {
            assert_eq!(arrow_type(&t), DataType::Utf8);
        }
    }

    #[test]
    fn driver_rows_become_a_batch() {
        use GenericType::*;
        let s = schema(vec![
            ("i", Int),
            ("b", Bigint),
            ("d", Decimal(Some((10, 2)))),
            ("dt", Date),
            ("ts", Timestamp),
            ("j", Other("jsonb".into())),
            ("f", Boolean),
        ]);
        let rows: Vec<Row> = vec![
            vec![
                json!("7"),
                json!("9007199254740993"),
                json!("12.50"),
                json!("2026-11-28"),
                json!("2026-11-28 10:00:00.250"),
                json!({"a": 1}),
                json!("t"),
            ],
            vec![
                json!(7),
                json!(5),
                json!(12.5),
                json!("2026-11-28"),
                json!("2026-11-28T10:00:00-03:00"),
                json!([1, 2]),
                json!(0),
            ],
            vec![Value::Null; 7],
        ];
        let batch = to_batch(s, &rows).unwrap();
        assert_eq!(batch.num_rows(), 3);
        let i = batch.column(0).as_any().downcast_ref::<Int32Array>().unwrap();
        assert_eq!((i.value(0), i.value(1), i.is_null(2)), (7, 7, true));
        let b = batch.column(1).as_any().downcast_ref::<Int64Array>().unwrap();
        assert_eq!(b.value(0), 9007199254740993);
        let d = batch.column(2).as_any().downcast_ref::<Decimal128Array>().unwrap();
        assert_eq!((d.value(0), d.value(1)), (1250, 1250));
        let dt = batch.column(3).as_any().downcast_ref::<Date32Array>().unwrap();
        assert_eq!(dt.value(0), 20_785);
        let ts = batch
            .column(4)
            .as_any()
            .downcast_ref::<TimestampMicrosecondArray>()
            .unwrap();
        assert_eq!(ts.value(0), utc_micros("2026-11-28 10:00:00.250"));
        assert_eq!(ts.value(1), utc_micros("2026-11-28 13:00:00"));
        let j = batch.column(5).as_any().downcast_ref::<StringArray>().unwrap();
        assert_eq!((j.value(0), j.value(1)), (r#"{"a":1}"#, "[1,2]"));
        let f = batch.column(6).as_any().downcast_ref::<BooleanArray>().unwrap();
        assert_eq!((f.value(0), f.value(1)), (true, false));
    }

    #[test]
    fn a_bad_value_names_its_column() {
        let s = schema(vec![("qty", GenericType::Int)]);
        let err = to_batch(s, &[vec![json!("abc")]]).unwrap_err().to_string();
        assert!(err.contains("qty") && err.contains("abc"), "{err}");
    }

    #[test]
    fn batches_render_as_the_postgres_driver() {
        use GenericType::*;
        let s = schema(vec![
            ("i", Int),
            ("b", Bigint),
            ("d", Decimal(Some((10, 2)))),
            ("dt", Date),
            ("ts", Timestamp),
            ("x", Double),
        ]);
        let rows: Vec<Row> = vec![
            vec![
                json!(7),
                json!("9007199254740993"),
                json!("12.50"),
                json!("2026-11-28"),
                json!("2026-11-28 10:00:00.250"),
                json!(1.5),
            ],
            vec![Value::Null; 6],
        ];
        let (cols, out) = to_rows(&[to_batch(s, &rows).unwrap()]).unwrap();
        assert_eq!(cols[1].type_, Bigint);
        assert_eq!(out[0][0], json!(7));
        assert_eq!(out[0][1], json!("9007199254740993"));
        assert_eq!(out[0][2], json!("12.50"));
        assert_eq!(out[0][3], json!("2026-11-28"));
        let pg = format_timestamp(utc_micros("2026-11-28 10:00:00.250") - PG_EPOCH_OFFSET_MICROS);
        assert_eq!(out[0][4], json!(pg));
        assert_eq!(out[0][4], json!("2026-11-28T10:00:00.250"));
        assert_eq!(out[0][5], json!(1.5));
        assert!(out[1].iter().all(Value::is_null));
    }
}
