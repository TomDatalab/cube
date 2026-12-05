//! A TDS 5.0 client (the protocol of SAP ASE, formerly Sybase ASE, and of
//! SAP IQ): login, language commands and their results. Written after
//! FreeTDS (`src/tds/login.c`, `token.c`); integers travel little-endian, as
//! the login asks.

use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::error::{DriverError, Result};

const PKT_LOGIN: u8 = 0x02;
const PKT_NORMAL: u8 = 0x0F;
const HEADER: usize = 8;
const PACKET: usize = 512;

const TOKEN_LANGUAGE: u8 = 0x21;
const TOKEN_LOGINACK: u8 = 0xAD;
const TOKEN_ROWFMT: u8 = 0xEE;
const TOKEN_ROWFMT2: u8 = 0x61;
const TOKEN_ROW: u8 = 0xD1;
const TOKEN_DONE: u8 = 0xFD;
const TOKEN_DONEPROC: u8 = 0xFE;
const TOKEN_DONEINPROC: u8 = 0xFF;
const TOKEN_EED: u8 = 0xE5;
const TOKEN_RETURNSTATUS: u8 = 0x79;
const TOKEN_ORDERBY: u8 = 0xA9;
const TOKEN_ORDERBY2: u8 = 0x22;
const TOKEN_PARAMFMT2: u8 = 0x20;

/// The capabilities an older isql/sqsh asks for: the server then sends no
/// type this client does not read.
const CAPABILITIES: [u8; 18] = [0x01, 0x07, 0x03, 109, 127, 0xFF, 0xFF, 0xFF, 0xFE, 0x02, 0x07, 0x00, 0x00, 0x0A, 104, 0x00, 0x00, 0x00];

/// A column of a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnFormat {
    pub name: String,
    pub type_id: u8,
    /// 0: fixed, 1: 1-byte length, 4: text/image, 5: 4-byte length.
    pub varint: u8,
    pub size: u32,
    pub precision: u8,
    pub scale: u8,
    /// The server's user type (34/35: UNICHAR/UNIVARCHAR inside LONGBINARY).
    pub user_type: u32,
}

/// One statement's answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub columns: Vec<ColumnFormat>,
    pub rows: Vec<Vec<Value>>,
}

fn protocol(message: impl Into<String>) -> DriverError {
    DriverError::Connection { pool_name: "sybase".to_string(), message: message.into() }
}

/// `text` padded with zeros to `size`, then its length (a login field).
fn login_string(out: &mut Vec<u8>, text: &str, size: usize) {
    let bytes = text.as_bytes();
    let n = bytes.len().min(size);
    out.extend_from_slice(&bytes[..n]);
    out.extend(std::iter::repeat_n(0u8, size - n));
    out.push(n as u8);
}

/// The login record (`tds_send_login`, TDS 5.0, no encryption).
pub fn login_record(user: &str, password: &str, app: &str, server: &str, charset: &str) -> Vec<u8> {
    let mut p = Vec::with_capacity(600);
    login_string(&mut p, "cube", 30);
    login_string(&mut p, user, 30);
    login_string(&mut p, password, 30);
    login_string(&mut p, &std::process::id().to_string(), 30);
    // Byte orders and formats: int2 LE, int4 LE, ASCII, IEEE LE float, date LE; usedb.
    p.extend_from_slice(&[0x03, 0x01, 0x06, 0x0a, 0x09, 0x01]);
    p.push(1); // not bulk copy
    p.extend_from_slice(&[0, 0]);
    p.extend_from_slice(&0i32.to_le_bytes());
    p.extend_from_slice(&[0, 0, 0]);
    login_string(&mut p, app, 30);
    login_string(&mut p, server, 30);
    let pw = &password.as_bytes()[..password.len().min(253)];
    p.push(0);
    p.push(pw.len() as u8);
    p.extend_from_slice(pw);
    p.extend(std::iter::repeat_n(0u8, 253 - pw.len()));
    p.push(pw.len() as u8 + 2);
    p.extend_from_slice(&[5, 0, 0, 0]); // TDS 5.0
    login_string(&mut p, "CT-Library", 10);
    p.extend_from_slice(&[5, 0, 0, 0]);
    p.extend_from_slice(&[0x00, 13, 17]);
    login_string(&mut p, "", 30); // language: the server's
    p.push(0);
    p.extend_from_slice(&[0, 0]); // oldsecure
    p.push(0); // seclogin
    p.extend(std::iter::repeat_n(0u8, 10));
    login_string(&mut p, charset, 30);
    p.push(1);
    login_string(&mut p, &PACKET.to_string(), 6);
    p.extend_from_slice(&[0, 0, 0, 0]);
    p.push(0xE2);
    p.extend_from_slice(&(CAPABILITIES.len() as u16).to_le_bytes());
    p.extend_from_slice(&CAPABILITIES);
    p
}

/// A language command (`TDS_LANGUAGE`, no parameters).
pub fn language(sql: &str) -> Vec<u8> {
    let mut p = Vec::with_capacity(sql.len() + 6);
    p.push(TOKEN_LANGUAGE);
    p.extend_from_slice(&((sql.len() + 1) as u32).to_le_bytes());
    p.push(0);
    p.extend_from_slice(sql.as_bytes());
    p
}

/// `payload` as packets of `kind`.
pub fn packets(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + HEADER * (payload.len() / (PACKET - HEADER) + 1));
    let chunks: Vec<&[u8]> = if payload.is_empty() { vec![&[][..]] } else { payload.chunks(PACKET - HEADER).collect() };
    let last = chunks.len() - 1;
    for (i, chunk) in chunks.iter().enumerate() {
        out.push(kind);
        out.push(if i == last { 1 } else { 0 });
        out.extend_from_slice(&((chunk.len() + HEADER) as u16).to_be_bytes());
        out.extend_from_slice(&[0, 0, ((i + 1) % 256) as u8, 0]);
        out.extend_from_slice(chunk);
    }
    out
}

/// Reads bytes of a response buffer.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.at + n > self.data.len() {
            return Err(protocol("the server's answer ended early"));
        }
        let s = &self.data[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn str8(&mut self) -> Result<String> {
        let n = self.u8()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn done(&self) -> bool {
        self.at >= self.data.len()
    }
}

fn i_le(bytes: &[u8]) -> i64 {
    match bytes.len() {
        1 => bytes[0] as i64,
        2 => i16::from_le_bytes(bytes.try_into().unwrap()) as i64,
        4 => i32::from_le_bytes(bytes.try_into().unwrap()) as i64,
        8 => i64::from_le_bytes(bytes.try_into().unwrap()),
        _ => 0,
    }
}

fn u_le(bytes: &[u8]) -> u64 {
    let mut buf = [0u8; 8];
    buf[..bytes.len().min(8)].copy_from_slice(&bytes[..bytes.len().min(8)]);
    u64::from_le_bytes(buf)
}

fn epoch_1900() -> chrono::NaiveDateTime {
    chrono::NaiveDate::from_ymd_opt(1900, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap()
}

fn fmt_ts(t: chrono::NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3f").to_string()
}

/// A number with `scale` decimals from its unscaled digits.
fn scaled(unscaled: i128, scale: u8) -> String {
    if scale == 0 {
        return unscaled.to_string();
    }
    let negative = unscaled < 0;
    let digits = unscaled.unsigned_abs().to_string();
    let scale = scale as usize;
    let padded = if digits.len() <= scale { format!("{}{digits}", "0".repeat(scale - digits.len() + 1)) } else { digits };
    let (int, frac) = padded.split_at(padded.len() - scale);
    format!("{}{int}.{frac}", if negative { "-" } else { "" })
}

/// A value of `col` from its bytes (never empty: an empty one is NULL).
pub fn decode(col: &ColumnFormat, b: &[u8]) -> Value {
    let s = |v: String| Value::String(v);
    match col.type_id {
        // Integers (INTN by its length), unsigned ones.
        48 | 52 | 56 | 191 | 38 | 176 => s(if col.type_id == 48 { b[0].to_string() } else { i_le(b).to_string() }),
        64 | 65 | 66 | 67 | 68 => s(u_le(b).to_string()),
        50 | 104 => Value::Bool(b[0] != 0),
        // REAL, FLOAT, FLTN.
        59 => s(f32::from_le_bytes(b.try_into().unwrap_or([0; 4])).to_string()),
        62 => s(f64::from_le_bytes(b.try_into().unwrap_or([0; 8])).to_string()),
        109 => s(if b.len() == 4 { f32::from_le_bytes(b.try_into().unwrap()).to_string() } else { f64::from_le_bytes(b.try_into().unwrap_or([0; 8])).to_string() }),
        // NUMERIC / DECIMAL: a sign byte, then the magnitude big-endian.
        108 | 106 => {
            let mut magnitude: i128 = 0;
            for byte in &b[1..] {
                magnitude = magnitude.wrapping_mul(256).wrapping_add(*byte as i128);
            }
            s(scaled(if b[0] == 0 { magnitude } else { -magnitude }, col.scale))
        }
        // MONEY: high then low 4-byte halves; SMALLMONEY: 4 bytes; ten-thousandths.
        60 | 122 | 110 => {
            let v = if b.len() == 8 {
                ((i32::from_le_bytes(b[0..4].try_into().unwrap()) as i64) << 32) | (u32::from_le_bytes(b[4..8].try_into().unwrap()) as i64)
            } else {
                i_le(b)
            };
            s(scaled(v as i128, 4))
        }
        // DATETIME: days since 1900 and 1/300 s; SMALLDATETIME: days and minutes.
        61 | 58 | 111 => {
            let t = if b.len() == 8 {
                let days = i32::from_le_bytes(b[0..4].try_into().unwrap());
                let ticks = u32::from_le_bytes(b[4..8].try_into().unwrap()) as i64;
                epoch_1900() + chrono::Duration::days(days as i64) + chrono::Duration::milliseconds(ticks * 10 / 3)
            } else {
                let days = u16::from_le_bytes(b[0..2].try_into().unwrap());
                let minutes = u16::from_le_bytes(b[2..4].try_into().unwrap());
                epoch_1900() + chrono::Duration::days(days as i64) + chrono::Duration::minutes(minutes as i64)
            };
            s(fmt_ts(t))
        }
        // DATE: days since 1900; TIME: 1/300 s since midnight.
        49 | 123 => s(fmt_ts(epoch_1900() + chrono::Duration::days(i32::from_le_bytes(b.try_into().unwrap_or([0; 4])) as i64))),
        51 | 147 => {
            let ms = u32::from_le_bytes(b.try_into().unwrap_or([0; 4])) as i64 * 10 / 3;
            let t = chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap() + chrono::Duration::milliseconds(ms);
            s(t.format("%H:%M:%S%.3f").to_string())
        }
        // BIGDATETIME: microseconds since 0000-01-01; BIGTIME: since midnight.
        187 => {
            let micros = u_le(b) as i64;
            let start = chrono::NaiveDate::from_ymd_opt(0, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
            s(fmt_ts(start + chrono::Duration::microseconds(micros)))
        }
        188 => {
            let t = chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap() + chrono::Duration::microseconds(u_le(b) as i64);
            s(t.format("%H:%M:%S%.3f").to_string())
        }
        // LONGBINARY carrying UNICHAR/UNIVARCHAR, and UNITEXT: UTF-16LE.
        225 if matches!(col.user_type, 34 | 35) => {
            let units: Vec<u16> = b.chunks(2).map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
            s(String::from_utf16_lossy(&units))
        }
        // Binary, image, long binary.
        45 | 37 | 34 | 225 => {
            use base64::Engine;
            s(base64::engine::general_purpose::STANDARD.encode(b))
        }
        174 => {
            let units: Vec<u16> = b.chunks(2).map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
            s(String::from_utf16_lossy(&units))
        }
        // Text kinds: CHAR, VARCHAR, TEXT, LONGCHAR, and anything else.
        _ => s(String::from_utf8_lossy(b).trim_end_matches('\0').to_string()),
    }
}

/// The fixed size of a type that has no length on the wire.
fn fixed_size(type_id: u8) -> Option<usize> {
    Some(match type_id {
        48 | 50 | 176 | 64 => 1,
        52 | 65 => 2,
        56 | 59 | 58 | 122 | 49 | 51 | 66 => 4,
        62 | 61 | 60 | 191 | 67 | 187 | 188 => 8,
        _ => return None,
    })
}

fn varint_of(type_id: u8) -> u8 {
    match type_id {
        34 | 35 | 174 | 163 => 4,
        175 | 225 => 5,
        t if fixed_size(t).is_some() => 0,
        _ => 1,
    }
}

/// One column's format (`tds_get_data_info`), after its name and flags.
fn column_format(r: &mut Reader<'_>, wide: bool) -> Result<ColumnFormat> {
    let name = if wide {
        // ROWFMT2: label, catalog, schema, table, column names.
        let label = r.str8()?;
        for _ in 0..4 {
            r.str8()?;
        }
        label
    } else {
        r.str8()?
    };
    if wide {
        r.u32()?; // status
    } else {
        r.u8()?; // status
    }
    let user_type = r.u32()?;
    let type_id = r.u8()?;
    let varint = varint_of(type_id);
    let mut col = ColumnFormat { name, type_id, varint, size: 0, precision: 0, scale: 0, user_type };
    match varint {
        0 => col.size = fixed_size(type_id).unwrap_or(0) as u32,
        1 => col.size = r.u8()? as u32,
        4 => {
            col.size = r.u32()?;
            let n = r.u16()? as usize;
            r.take(n)?; // table name
        }
        _ => col.size = r.u32()?,
    }
    if matches!(type_id, 106 | 108) {
        col.precision = r.u8()?;
        col.scale = r.u8()?;
    }
    r.str8()?; // locale
    Ok(col)
}

/// A server message (`EED`): its number, severity and text.
fn eed(r: &mut Reader<'_>) -> Result<(u32, u8, String)> {
    let number = r.u32()?;
    let _state = r.u8()?;
    let class = r.u8()?;
    let n = r.u8()? as usize;
    r.take(n)?;
    let _status = r.u8()?;
    let _tran = r.u16()?;
    let len = r.u16()? as usize;
    let text = String::from_utf8_lossy(r.take(len)?).trim_end().to_string();
    let server = r.u8()? as usize;
    r.take(server)?;
    let proc_len = r.u8()? as usize;
    r.take(proc_len)?;
    r.u16()?;
    Ok((number, class, text))
}

/// The answers of a response: each result set in order, or the first error.
pub fn parse(data: &[u8]) -> Result<Vec<Answer>> {
    let mut r = Reader { data, at: 0 };
    let mut answers = Vec::new();
    let mut current: Option<Answer> = None;
    let mut error: Option<String> = None;
    while !r.done() {
        let token = r.u8()?;
        match token {
            TOKEN_ROWFMT | TOKEN_ROWFMT2 => {
                let wide = token == TOKEN_ROWFMT2;
                let len = if wide { r.u32()? as usize } else { r.u16()? as usize };
                let end = r.at + len;
                let n = r.u16()? as usize;
                let mut columns = Vec::with_capacity(n);
                for _ in 0..n {
                    columns.push(column_format(&mut r, wide)?);
                }
                r.at = end;
                if let Some(done) = current.take() {
                    answers.push(done);
                }
                current = Some(Answer { columns, rows: Vec::new() });
            }
            TOKEN_ROW => {
                let answer = current.as_mut().ok_or_else(|| protocol("a row before its format"))?;
                let mut row = Vec::with_capacity(answer.columns.len());
                for col in &answer.columns {
                    let bytes: Option<&[u8]> = match col.varint {
                        0 => Some(r.take(col.size as usize)?),
                        1 => {
                            let n = r.u8()? as usize;
                            if n == 0 { None } else { Some(r.take(n)?) }
                        }
                        4 => {
                            let ptr = r.u8()? as usize;
                            if ptr == 0 {
                                None
                            } else {
                                r.take(ptr + 8)?; // text pointer and timestamp
                                let n = r.u32()? as usize;
                                Some(r.take(n)?)
                            }
                        }
                        _ => {
                            let n = r.u32()? as usize;
                            if n == 0 { None } else { Some(r.take(n)?) }
                        }
                    };
                    row.push(match bytes {
                        None => Value::Null,
                        Some(b) if b.is_empty() => Value::Null,
                        Some(b) => decode(col, b),
                    });
                }
                answer.rows.push(row);
            }
            TOKEN_DONE | TOKEN_DONEPROC | TOKEN_DONEINPROC => {
                r.take(8)?;
                if let Some(done) = current.take() {
                    answers.push(done);
                }
            }
            TOKEN_RETURNSTATUS => {
                r.take(4)?;
            }
            TOKEN_EED => {
                let len = r.u16()? as usize;
                let end = r.at + len;
                let (number, class, text) = eed(&mut r)?;
                r.at = end;
                if class > 10 && error.is_none() {
                    error = Some(format!("{text} (Msg {number}, Level {class})"));
                }
            }
            TOKEN_ORDERBY2 | TOKEN_PARAMFMT2 => {
                let len = r.u32()? as usize;
                r.take(len)?;
            }
            TOKEN_ORDERBY => {
                let len = r.u16()? as usize;
                r.take(len)?;
            }
            // Every other token of TDS 5.0 has a 2-byte length.
            _ => {
                let len = r.u16()? as usize;
                r.take(len)?;
            }
        }
    }
    if let Some(done) = current.take() {
        answers.push(done);
    }
    match error {
        Some(message) => Err(DriverError::Database { message, code: None }),
        None => Ok(answers),
    }
}

/// Whether a login answer accepts the login (`LOGINACK` status 5), and
/// its error otherwise.
pub fn login_accepted(data: &[u8]) -> Result<()> {
    let mut r = Reader { data, at: 0 };
    let mut message = None;
    while !r.done() {
        let token = r.u8()?;
        match token {
            TOKEN_LOGINACK => {
                let len = r.u16()? as usize;
                let status = r.u8()?;
                r.take(len - 1)?;
                if status == 5 {
                    return Ok(());
                }
            }
            TOKEN_EED => {
                let len = r.u16()? as usize;
                let end = r.at + len;
                let (number, class, text) = eed(&mut r)?;
                r.at = end;
                if class > 10 && message.is_none() {
                    message = Some(format!("{text} (Msg {number})"));
                }
            }
            TOKEN_DONE | TOKEN_DONEPROC | TOKEN_DONEINPROC => {
                r.take(8)?;
            }
            _ => {
                let len = r.u16()? as usize;
                r.take(len)?;
            }
        }
    }
    Err(protocol(message.unwrap_or_else(|| "the server refused the login".to_string())))
}

/// A connection.
pub struct Connection {
    stream: TcpStream,
}

impl Connection {
    pub async fn connect(host: &str, port: u16, user: &str, password: &str, server: &str, charset: &str) -> Result<Self> {
        let stream = tokio::time::timeout(Duration::from_secs(30), TcpStream::connect((host, port)))
            .await
            .map_err(|_| protocol(format!("{host}:{port}: no answer in 30s")))?
            .map_err(|e| protocol(format!("{host}:{port}: {e}")))?;
        stream.set_nodelay(true).ok();
        let mut conn = Self { stream };
        conn.send(PKT_LOGIN, &login_record(user, password, "cube", server, charset)).await?;
        let answer = conn.receive().await?;
        login_accepted(&answer)?;
        Ok(conn)
    }

    async fn send(&mut self, kind: u8, payload: &[u8]) -> Result<()> {
        self.stream.write_all(&packets(kind, payload)).await.map_err(|e| protocol(e.to_string()))
    }

    /// One whole response (its packets put together).
    async fn receive(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        loop {
            let mut header = [0u8; HEADER];
            self.stream.read_exact(&mut header).await.map_err(|e| protocol(format!("the connection closed: {e}")))?;
            let len = u16::from_be_bytes([header[2], header[3]]) as usize;
            if len < HEADER {
                return Err(protocol("a malformed packet"));
            }
            let start = out.len();
            out.resize(start + len - HEADER, 0);
            self.stream.read_exact(&mut out[start..]).await.map_err(|e| protocol(e.to_string()))?;
            if header[1] & 0x01 != 0 {
                return Ok(out);
            }
        }
    }

    /// Runs `sql`: every result set it makes.
    pub async fn execute(&mut self, sql: &str) -> Result<Vec<Answer>> {
        self.send(PKT_NORMAL, &language(sql)).await?;
        let data = self.receive().await?;
        parse(&data)
    }
}
