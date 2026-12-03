//! Libraries every plugin gets, with no grant and no I/O (Stage 13b T2,
//! design §14): `json` and `hash`.
//!
//! - `json.encode(value)`: a table whose keys are exactly `1..n` is an
//!   array (an empty table too), any other an object with string keys;
//!   `json.null` stands for null. At most [`MAX_DEPTH`] deep (a cycle is
//!   refused as too deep) and [`MAX_JSON`] bytes; NaN and infinities are
//!   refused. Objects come out with their keys sorted.
//! - `json.decode(text)`: the value, `json.null` for null.
//! - `hash.sha256(text)`: lowercase hex.

use mlua::{Lua, Table, Value};

/// Nesting, at most.
pub const MAX_DEPTH: usize = 128;
/// Text in or out, at most.
pub const MAX_JSON: usize = 16 << 20;

fn err(m: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(m.into())
}

/// The `json` table.
pub(crate) fn json_library(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    let null = lua.create_table()?;
    null.set_readonly(true);
    t.raw_set("null", null.clone())?;
    let null_enc = null.clone();
    t.raw_set(
        "encode",
        lua.create_function(move |_, v: Value| {
            let json = to_json(&v, &null_enc, 0)?;
            let text =
                serde_json::to_string(&json).map_err(|e| err(format!("json.encode: {e}")))?;
            if text.len() > MAX_JSON {
                return Err(err(format!("json.encode: over {MAX_JSON} bytes")));
            }
            Ok(text)
        })?,
    )?;
    t.raw_set(
        "decode",
        lua.create_function(move |lua, text: mlua::LuaString| {
            let bytes = text.as_bytes();
            if bytes.len() > MAX_JSON {
                return Err(err(format!("json.decode: over {MAX_JSON} bytes")));
            }
            let json: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|e| err(format!("json.decode: {e}")))?;
            from_json(lua, &json, &null, 0)
        })?,
    )?;
    t.set_readonly(true);
    Ok(t)
}

pub(crate) fn to_json(v: &Value, null: &Table, depth: usize) -> mlua::Result<serde_json::Value> {
    use serde_json::Value as J;
    if depth > MAX_DEPTH {
        return Err(err(format!(
            "json.encode: deeper than {MAX_DEPTH} (or a cycle)"
        )));
    }
    Ok(match v {
        Value::Nil => J::Null,
        Value::Boolean(b) => J::Bool(*b),
        Value::Integer(n) => J::from(*n),
        Value::Number(n) if !n.is_finite() => {
            return Err(err("json.encode: NaN and infinities have no JSON"));
        }
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => J::from(*n as i64),
        Value::Number(n) => serde_json::Number::from_f64(*n).map_or(J::Null, J::Number),
        Value::String(s) => J::String(s.to_str()?.to_owned()),
        Value::Table(t) if t.equals(null)? => J::Null,
        Value::Table(t) => {
            let n = t.raw_len();
            let mut count = 0usize;
            let mut is_array = true;
            for pair in t.clone().pairs::<Value, Value>() {
                let (k, _) = pair?;
                count += 1;
                match k {
                    Value::Integer(i) if i >= 1 && (i as usize) <= n => {}
                    Value::Number(f) if f.fract() == 0.0 && f >= 1.0 && f <= (n as f64) => {}
                    _ => is_array = false,
                }
            }
            if is_array && count == n {
                let mut list = Vec::with_capacity(n);
                for i in 1..=n {
                    list.push(to_json(&t.raw_get::<Value>(i)?, null, depth + 1)?);
                }
                J::Array(list)
            } else {
                let mut map = serde_json::Map::new();
                for pair in t.clone().pairs::<Value, Value>() {
                    let (k, v) = pair?;
                    let Value::String(k) = k else {
                        return Err(err("json.encode: an object's keys are strings"));
                    };
                    map.insert(k.to_str()?.to_owned(), to_json(&v, null, depth + 1)?);
                }
                J::Object(map)
            }
        }
        other => {
            return Err(err(format!(
                "json.encode: a {} has no JSON",
                other.type_name()
            )));
        }
    })
}

pub(crate) fn from_json(
    lua: &Lua,
    j: &serde_json::Value,
    null: &Table,
    depth: usize,
) -> mlua::Result<Value> {
    use serde_json::Value as J;
    if depth > MAX_DEPTH {
        return Err(err(format!("json.decode: deeper than {MAX_DEPTH}")));
    }
    Ok(match j {
        J::Null => Value::Table(null.clone()),
        J::Bool(b) => Value::Boolean(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) if i.unsigned_abs() < (1 << 53) => Value::Integer(i),
            _ => Value::Number(n.as_f64().unwrap_or(f64::NAN)),
        },
        J::String(s) => Value::String(lua.create_string(s)?),
        J::Array(list) => {
            let t = lua.create_table_with_capacity(list.len(), 0)?;
            for v in list {
                t.raw_push(from_json(lua, v, null, depth + 1)?)?;
            }
            Value::Table(t)
        }
        J::Object(map) => {
            let t = lua.create_table_with_capacity(0, map.len())?;
            for (k, v) in map {
                t.raw_set(k.as_str(), from_json(lua, v, null, depth + 1)?)?;
            }
            Value::Table(t)
        }
    })
}

/// The `hash` table.
pub(crate) fn hash_library(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.raw_set(
        "sha256",
        lua.create_function(|_, text: mlua::LuaString| {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let digest = sha256(&text.as_bytes());
            let mut hex = [0u8; 64];
            for (i, &b) in digest.iter().enumerate() {
                hex[i * 2] = HEX[(b >> 4) as usize];
                hex[i * 2 + 1] = HEX[(b & 0x0f) as usize];
            }
            Ok(String::from_utf8(hex.to_vec()).expect("ascii hex"))
        })?,
    )?;
    t.set_readonly(true);
    Ok(t)
}

/// SHA-256 (FIPS 180-4).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// The `time` table (Stage 14a; Emacs's `current-time` and
/// `format-time-string`): the wall clock, not the editor's (a replay
/// sees today's date).
/// - `time.now()`: seconds since the Unix epoch, with fractions.
/// - `time.date(format?, t?, {utc?})`: `t` (default now) formatted with
///   strftime's directives (default `"%Y-%m-%d %H:%M:%S"`), in the system's
///   time zone unless `utc`.
/// - `time.parts(t?, {utc?})`: `{year, month, day, hour, min, sec, wday,
///   yday, offset}` (`wday` 1 = Monday; `offset` in seconds east of UTC).
pub(crate) fn time_library(lua: &Lua) -> mlua::Result<Table> {
    fn zoned(t: Option<f64>, opts: &Option<Table>) -> mlua::Result<jiff::Zoned> {
        let ts = match t {
            None => jiff::Timestamp::now(),
            Some(t) if t.is_finite() => {
                let secs = t.floor();
                let nanos = ((t - secs) * 1e9) as i32;
                jiff::Timestamp::new(secs as i64, nanos).map_err(|e| err(format!("time: {e}")))?
            }
            Some(_) => return Err(err("time: not a finite number of seconds")),
        };
        let utc = match opts {
            Some(o) => o.get::<Option<bool>>("utc")?.unwrap_or(false),
            None => false,
        };
        let tz = if utc {
            jiff::tz::TimeZone::UTC
        } else {
            jiff::tz::TimeZone::system()
        };
        Ok(ts.to_zoned(tz))
    }
    let t = lua.create_table()?;
    t.raw_set(
        "now",
        lua.create_function(|_, ()| {
            let ts = jiff::Timestamp::now();
            Ok(ts.as_second() as f64 + f64::from(ts.subsec_nanosecond()) / 1e9)
        })?,
    )?;
    t.raw_set(
        "date",
        lua.create_function(
            |_, (fmt, when, opts): (Option<String>, Option<f64>, Option<Table>)| {
                let fmt = fmt.unwrap_or_else(|| "%Y-%m-%d %H:%M:%S".to_owned());
                if fmt.len() > 256 {
                    return Err(err("time.date: a format of at most 256 bytes"));
                }
                let z = zoned(when, &opts)?;
                let mut out = String::new();
                jiff::fmt::strtime::BrokenDownTime::from(&z)
                    .format(&fmt, &mut out)
                    .map_err(|e| err(format!("time.date: {e}")))?;
                Ok(out)
            },
        )?,
    )?;
    t.raw_set(
        "parts",
        lua.create_function(|lua, (when, opts): (Option<f64>, Option<Table>)| {
            let z = zoned(when, &opts)?;
            let p = lua.create_table_with_capacity(0, 9)?;
            p.raw_set("year", i64::from(z.year()))?;
            p.raw_set("month", i64::from(z.month()))?;
            p.raw_set("day", i64::from(z.day()))?;
            p.raw_set("hour", i64::from(z.hour()))?;
            p.raw_set("min", i64::from(z.minute()))?;
            p.raw_set("sec", i64::from(z.second()))?;
            p.raw_set("wday", i64::from(z.weekday().to_monday_one_offset()))?;
            p.raw_set("yday", i64::from(z.day_of_year()))?;
            p.raw_set("offset", i64::from(z.offset().seconds()))?;
            Ok(p)
        })?,
    )?;
    t.set_readonly(true);
    Ok(t)
}

/// The `base64` table (Stage 14; Emacs's base64-encode-string):
/// `encode(text)` and `decode(text)` (standard alphabet, `=` padding;
/// decoding ignores whitespace and returns nil and why on bad input).
pub(crate) fn base64_library(lua: &Lua) -> mlua::Result<Table> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let t = lua.create_table()?;
    t.raw_set(
        "encode",
        lua.create_function(|lua, text: mlua::LuaString| {
            let bytes = text.as_bytes();
            if bytes.len() > MAX_JSON {
                return Err(err(format!("base64.encode: over {MAX_JSON} bytes")));
            }
            let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
            for chunk in bytes.chunks(3) {
                let n = chunk
                    .iter()
                    .enumerate()
                    .fold(0u32, |n, (i, &b)| n | (u32::from(b) << (16 - 8 * i)));
                for i in 0..4 {
                    if i <= chunk.len() {
                        out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]);
                    } else {
                        out.push(b'=');
                    }
                }
            }
            lua.create_string(&out)
        })?,
    )?;
    t.raw_set(
        "decode",
        lua.create_function(|lua, text: mlua::LuaString| {
            let bytes = text.as_bytes();
            if bytes.len() > MAX_JSON {
                return Err(err(format!("base64.decode: over {MAX_JSON} bytes")));
            }
            let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
            let (mut acc, mut bits) = (0u32, 0u32);
            let mut ended = false;
            for &c in bytes.iter() {
                let v = match c {
                    b'A'..=b'Z' => c - b'A',
                    b'a'..=b'z' => c - b'a' + 26,
                    b'0'..=b'9' => c - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    b'=' => {
                        ended = true;
                        continue;
                    }
                    b' ' | b'\n' | b'\r' | b'\t' => continue,
                    _ => {
                        return Ok((Value::Nil, Some("not base64".to_owned())));
                    }
                };
                if ended {
                    return Ok((Value::Nil, Some("text after padding".to_owned())));
                }
                acc = (acc << 6) | u32::from(v);
                bits += 6;
                if bits >= 8 {
                    bits -= 8;
                    out.push((acc >> bits) as u8);
                    acc &= (1 << bits) - 1;
                }
            }
            Ok((Value::String(lua.create_string(&out)?), None))
        })?,
    )?;
    t.set_readonly(true);
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(d: [u8; 32]) -> String {
        d.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha256_meets_the_fips_vectors() {
        assert_eq!(
            hex(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            hex(sha256(&vec![b'a'; 1_000_000])),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }
}
