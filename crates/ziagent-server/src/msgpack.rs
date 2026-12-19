//! 零额外依赖的标准 MessagePack 编解码器（严格对齐 RFC / `pro_mpack` 线格式）。
//! 供 Rust 后台守护进程与 Flutter Desktop（纯 `AF_UNIX` / UDS）高频二进制通信使用。

use std::fmt;

use serde::de::{self, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{
    self, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant, SerializeTuple,
    SerializeTupleStruct, SerializeTupleVariant,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
impl ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self { Self(msg.to_string()) }
}
impl de::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self { Self(msg.to_string()) }
}

pub type Result<T> = std::result::Result<T, Error>;

/// 显式按 MessagePack `bin8/bin16/bin32` 编码传输原始字节（避免 `Vec<u8>` 被编码为整数数组）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MsgBytes(pub Vec<u8>);

impl Serialize for MsgBytes {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for MsgBytes {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct BytesVisitor;
        impl<'de> Visitor<'de> for BytesVisitor {
            type Value = MsgBytes;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("MessagePack binary bytes or u8 sequence")
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> std::result::Result<Self::Value, E> {
                Ok(MsgBytes(v.to_vec()))
            }
            fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> std::result::Result<Self::Value, E> {
                Ok(MsgBytes(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error> {
                let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(b) = seq.next_element::<u8>()? { out.push(b); }
                Ok(MsgBytes(out))
            }
        }
        deserializer.deserialize_bytes(BytesVisitor)
    }
}

pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    let mut ser = Serializer { out: Vec::with_capacity(256) };
    value.serialize(&mut ser)?;
    Ok(ser.out)
}

/// 单次分配完成 `4B magic + u32_le 长度 + MessagePack` 帧封装，消除中间缓冲区与 `memcpy`。
pub fn to_framed_vec<T: Serialize + ?Sized>(magic: [u8; 4], max_bytes: usize, value: &T) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(264);
    out.extend_from_slice(&magic);
    out.extend_from_slice(&[0u8; 4]);
    let mut ser = Serializer { out };
    value.serialize(&mut ser)?;
    let payload_len = ser.out.len() - 8;
    if payload_len == 0 || payload_len > max_bytes {
        return Err(Error(format!("IPC 帧超过上限或为空：{payload_len} B")));
    }
    ser.out[4..8].copy_from_slice(&(payload_len as u32).to_le_bytes());
    Ok(ser.out)
}

pub fn from_slice<'de, T: Deserialize<'de>>(bytes: &'de [u8]) -> Result<T> {
    let mut de = Deserializer { input: bytes, pos: 0 };
    let val = T::deserialize(&mut de)?;
    if de.pos != de.input.len() {
        return Err(Error(format!("MessagePack 尾部存在未消费字节（pos={}, len={}）", de.pos, de.input.len())));
    }
    Ok(val)
}

struct Serializer { out: Vec<u8> }

impl Serializer {
    fn write_len_header(out: &mut Vec<u8>, len: usize, fix: Option<(usize, u8)>, t8: Option<u8>, t16: u8, t32: u8, label: &str) -> Result<()> {
        if let Some((max_fix, base)) = fix && len <= max_fix {
            out.push(base | (len as u8));
        } else if let Some(tag8) = t8 && len <= u8::MAX as usize {
            out.extend_from_slice(&[tag8, len as u8]);
        } else if len <= u16::MAX as usize {
            out.push(t16);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        } else if len <= u32::MAX as usize {
            out.push(t32);
            out.extend_from_slice(&(len as u32).to_be_bytes());
        } else {
            return Err(Error(format!("{label}超出 MessagePack 上限")));
        }
        Ok(())
    }

    fn write_str(&mut self, s: &str) -> Result<()> {
        Self::write_len_header(&mut self.out, s.len(), Some((31, 0xa0)), Some(0xd9), 0xda, 0xdb, "字符串")?;
        self.out.extend_from_slice(s.as_bytes());
        Ok(())
    }

    fn write_container_header(out: &mut Vec<u8>, is_map: bool, len: usize) -> Result<()> {
        if is_map {
            Self::write_len_header(out, len, Some((15, 0x80)), None, 0xde, 0xdf, "映射")
        } else {
            Self::write_len_header(out, len, Some((15, 0x90)), None, 0xdc, 0xdd, "数组")
        }
    }
}

impl<'a> ser::Serializer for &'a mut Serializer {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a>;
    type SerializeTuple = Compound<'a>;
    type SerializeTupleStruct = Compound<'a>;
    type SerializeTupleVariant = Compound<'a>;
    type SerializeMap = Compound<'a>;
    type SerializeStruct = Compound<'a>;
    type SerializeStructVariant = Compound<'a>;

    fn serialize_bool(self, v: bool) -> Result<()> { self.out.push(if v { 0xc3 } else { 0xc2 }); Ok(()) }
    fn serialize_i8(self, v: i8) -> Result<()> { self.serialize_i64(i64::from(v)) }
    fn serialize_i16(self, v: i16) -> Result<()> { self.serialize_i64(i64::from(v)) }
    fn serialize_i32(self, v: i32) -> Result<()> { self.serialize_i64(i64::from(v)) }
    fn serialize_i64(self, v: i64) -> Result<()> {
        if v >= 0 { return self.serialize_u64(v as u64); }
        if v >= -32 { self.out.push((v as i8) as u8); }
        else if v >= i64::from(i8::MIN) { self.out.extend_from_slice(&[0xd0, (v as i8) as u8]); }
        else if v >= i64::from(i16::MIN) { self.out.push(0xd1); self.out.extend_from_slice(&(v as i16).to_be_bytes()); }
        else if v >= i64::from(i32::MIN) { self.out.push(0xd2); self.out.extend_from_slice(&(v as i32).to_be_bytes()); }
        else { self.out.push(0xd3); self.out.extend_from_slice(&v.to_be_bytes()); }
        Ok(())
    }
    fn serialize_u8(self, v: u8) -> Result<()> { self.serialize_u64(u64::from(v)) }
    fn serialize_u16(self, v: u16) -> Result<()> { self.serialize_u64(u64::from(v)) }
    fn serialize_u32(self, v: u32) -> Result<()> { self.serialize_u64(u64::from(v)) }
    fn serialize_u64(self, v: u64) -> Result<()> {
        if v <= 127 { self.out.push(v as u8); }
        else if v <= u64::from(u8::MAX) { self.out.extend_from_slice(&[0xcc, v as u8]); }
        else if v <= u64::from(u16::MAX) { self.out.push(0xcd); self.out.extend_from_slice(&(v as u16).to_be_bytes()); }
        else if v <= u64::from(u32::MAX) { self.out.push(0xce); self.out.extend_from_slice(&(v as u32).to_be_bytes()); }
        else { self.out.push(0xcf); self.out.extend_from_slice(&v.to_be_bytes()); }
        Ok(())
    }
    fn serialize_f32(self, v: f32) -> Result<()> { self.out.push(0xca); self.out.extend_from_slice(&v.to_be_bytes()); Ok(()) }
    fn serialize_f64(self, v: f64) -> Result<()> { self.out.push(0xcb); self.out.extend_from_slice(&v.to_be_bytes()); Ok(()) }
    fn serialize_char(self, v: char) -> Result<()> { let mut b = [0u8; 4]; self.write_str(v.encode_utf8(&mut b)) }
    fn serialize_str(self, v: &str) -> Result<()> { self.write_str(v) }
    fn serialize_bytes(self, v: &[u8]) -> Result<()> {
        Serializer::write_len_header(&mut self.out, v.len(), None, Some(0xc4), 0xc5, 0xc6, "字节数组")?;
        self.out.extend_from_slice(v);
        Ok(())
    }
    fn serialize_none(self) -> Result<()> { self.serialize_unit() }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<()> { value.serialize(self) }
    fn serialize_unit(self) -> Result<()> { self.out.push(0xc0); Ok(()) }
    fn serialize_unit_struct(self, _: &'static str) -> Result<()> { self.serialize_unit() }
    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<()> { self.write_str(variant) }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _: &'static str, value: &T) -> Result<()> { value.serialize(self) }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(self, _: &'static str, _: u32, variant: &'static str, value: &T) -> Result<()> {
        self.out.push(0x81);
        self.write_str(variant)?;
        value.serialize(self)
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq> { Compound::new(self, false, len) }
    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple> { Compound::new(self, false, Some(len)) }
    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<Self::SerializeTupleStruct> { Compound::new(self, false, Some(len)) }
    fn serialize_tuple_variant(self, _: &'static str, _: u32, variant: &'static str, len: usize) -> Result<Self::SerializeTupleVariant> {
        self.out.push(0x81); self.write_str(variant)?; Compound::new(self, false, Some(len))
    }
    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap> { Compound::new(self, true, len) }
    fn serialize_struct(self, _: &'static str, len: usize) -> Result<Self::SerializeStruct> { Compound::new(self, true, Some(len)) }
    fn serialize_struct_variant(self, _: &'static str, _: u32, variant: &'static str, len: usize) -> Result<Self::SerializeStructVariant> {
        self.out.push(0x81); self.write_str(variant)?; Compound::new(self, true, Some(len))
    }
}

struct Compound<'a> {
    parent: &'a mut Serializer,
    is_map: bool,
    known_len: bool,
    count: usize,
    buf: Option<Serializer>,
}

impl<'a> Compound<'a> {
    fn new(parent: &'a mut Serializer, is_map: bool, len: Option<usize>) -> Result<Self> {
        let (known_len, buf) = if let Some(n) = len {
            Serializer::write_container_header(&mut parent.out, is_map, n)?;
            (true, None)
        } else {
            (false, Some(Serializer { out: Vec::with_capacity(128) }))
        };
        Ok(Self { parent, is_map, known_len, count: 0, buf })
    }
    fn target(&mut self) -> &mut Serializer { self.buf.as_mut().unwrap_or(self.parent) }
    fn push_elem<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.count += 1;
        value.serialize(self.target())
    }
    fn push_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<()> {
        self.count += 1;
        let t = self.target();
        key.serialize(&mut *t)?;
        value.serialize(t)
    }
    fn finish(self) -> Result<()> {
        if !self.known_len && let Some(buf) = self.buf {
            Serializer::write_container_header(&mut self.parent.out, self.is_map, self.count)?;
            self.parent.out.extend_from_slice(&buf.out);
        }
        Ok(())
    }
}

macro_rules! impl_compound_seq {
    ($($trait:ident => $method:ident),* $(,)?) => {
        $(
            impl<'a> $trait for Compound<'a> {
                type Ok = ();
                type Error = Error;
                fn $method<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> { self.push_elem(value) }
                fn end(self) -> Result<()> { self.finish() }
            }
        )*
    };
}
impl_compound_seq!(
    SerializeSeq => serialize_element,
    SerializeTuple => serialize_element,
    SerializeTupleStruct => serialize_field,
    SerializeTupleVariant => serialize_field,
);

impl<'a> SerializeMap for Compound<'a> {
    type Ok = ();
    type Error = Error;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<()> { self.push_elem(key) }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> { value.serialize(self.target()) }
    fn end(self) -> Result<()> { self.finish() }
}

macro_rules! impl_compound_struct {
    ($($trait:ident),* $(,)?) => {
        $(
            impl<'a> $trait for Compound<'a> {
                type Ok = ();
                type Error = Error;
                fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<()> { self.push_field(key, value) }
                fn end(self) -> Result<()> { self.finish() }
            }
        )*
    };
}
impl_compound_struct!(SerializeStruct, SerializeStructVariant);

struct Deserializer<'de> { input: &'de [u8], pos: usize }

impl<'de> Deserializer<'de> {
    fn peek(&self) -> Result<u8> {
        self.input.get(self.pos).copied().ok_or_else(|| Error("MessagePack 数据意外截断".into()))
    }
    fn read_u8(&mut self) -> Result<u8> { let b = self.peek()?; self.pos += 1; Ok(b) }
    fn read_exact(&mut self, n: usize) -> Result<&'de [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| Error("长度溢出".into()))?;
        let s = self.input.get(self.pos..end).ok_or_else(|| Error("MessagePack 数据意外截断".into()))?;
        self.pos = end;
        Ok(s)
    }
    fn read_arr<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.read_exact(N)?.try_into().expect("slice length checked"))
    }
    fn read_u16(&mut self) -> Result<u16> { Ok(u16::from_be_bytes(self.read_arr()?)) }
    fn read_u32(&mut self) -> Result<u32> { Ok(u32::from_be_bytes(self.read_arr()?)) }
    fn read_u64(&mut self) -> Result<u64> { Ok(u64::from_be_bytes(self.read_arr()?)) }

    fn read_str_len(&mut self, tag: u8) -> Result<usize> {
        match tag {
            0xa0..=0xbf => Ok((tag & 0x1f) as usize),
            0xd9 => Ok(usize::from(self.read_u8()?)),
            0xda => Ok(usize::from(self.read_u16()?)),
            0xdb => Ok(self.read_u32()? as usize),
            _ => Err(Error(format!("期望字符串标记，收到 0x{tag:02x}"))),
        }
    }
    fn read_str(&mut self) -> Result<&'de str> {
        let tag = self.read_u8()?;
        let len = self.read_str_len(tag)?;
        std::str::from_utf8(self.read_exact(len)?).map_err(|e| Error(format!("无效 UTF-8：{e}")))
    }
    fn read_container_len(&mut self, tag: u8, fix_lo: u8, fix_hi: u8, t16: u8, t32: u8, label: &str) -> Result<usize> {
        if (fix_lo..=fix_hi).contains(&tag) { Ok((tag & 0x0f) as usize) }
        else if tag == t16 { Ok(usize::from(self.read_u16()?)) }
        else if tag == t32 { Ok(self.read_u32()? as usize) }
        else { Err(Error(format!("期望{label}标记，收到 0x{tag:02x}"))) }
    }
}

impl<'de, 'a> de::Deserializer<'de> for &'a mut Deserializer<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let tag = self.read_u8()?;
        match tag {
            0x00..=0x7f => visitor.visit_u64(u64::from(tag)),
            0xe0..=0xff => visitor.visit_i64(i64::from(tag as i8)),
            0x80..=0x8f | 0xde | 0xdf => {
                let len = self.read_container_len(tag, 0x80, 0x8f, 0xde, 0xdf, "映射")?;
                visitor.visit_map(Cursor { de: self, remaining: len })
            }
            0x90..=0x9f | 0xdc | 0xdd => {
                let len = self.read_container_len(tag, 0x90, 0x9f, 0xdc, 0xdd, "数组")?;
                visitor.visit_seq(Cursor { de: self, remaining: len })
            }
            0xa0..=0xbf | 0xd9..=0xdb => {
                let len = self.read_str_len(tag)?;
                let s = std::str::from_utf8(self.read_exact(len)?).map_err(|e| Error(format!("无效 UTF-8：{e}")))?;
                visitor.visit_borrowed_str(s)
            }
            0xc0 => visitor.visit_unit(),
            0xc2 => visitor.visit_bool(false),
            0xc3 => visitor.visit_bool(true),
            0xc4 => { let n = usize::from(self.read_u8()?); visitor.visit_borrowed_bytes(self.read_exact(n)?) }
            0xc5 => { let n = usize::from(self.read_u16()?); visitor.visit_borrowed_bytes(self.read_exact(n)?) }
            0xc6 => { let n = self.read_u32()? as usize; visitor.visit_borrowed_bytes(self.read_exact(n)?) }
            0xca => visitor.visit_f32(f32::from_be_bytes(self.read_arr()?)),
            0xcb => visitor.visit_f64(f64::from_be_bytes(self.read_arr()?)),
            0xcc => visitor.visit_u64(u64::from(self.read_u8()?)),
            0xcd => visitor.visit_u64(u64::from(self.read_u16()?)),
            0xce => visitor.visit_u64(u64::from(self.read_u32()?)),
            0xcf => visitor.visit_u64(self.read_u64()?),
            0xd0 => visitor.visit_i64(i64::from(self.read_u8()? as i8)),
            0xd1 => visitor.visit_i64(i64::from(i16::from_be_bytes(self.read_arr()?))),
            0xd2 => visitor.visit_i64(i64::from(i32::from_be_bytes(self.read_arr()?))),
            0xd3 => visitor.visit_i64(i64::from_be_bytes(self.read_arr()?)),
            _ => Err(Error(format!("不支持的 MessagePack 标记 0x{tag:02x}"))),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.peek()? == 0xc0 { self.pos += 1; visitor.visit_none() } else { visitor.visit_some(self) }
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_enum<V: Visitor<'de>>(self, _: &'static str, _: &'static [&'static str], visitor: V) -> Result<V::Value> {
        match self.peek()? {
            0xa0..=0xbf | 0xd9..=0xdb => visitor.visit_enum(self.read_str()?.into_deserializer()),
            0x80..=0x8f | 0xde | 0xdf => {
                let tag = self.read_u8()?;
                if self.read_container_len(tag, 0x80, 0x8f, 0xde, 0xdf, "映射")? != 1 {
                    return Err(Error("枚举映射长度必须为 1".into()));
                }
                visitor.visit_enum(EnumCursor { de: self })
            }
            other => Err(Error(format!("期望枚举标记，收到 0x{other:02x}"))),
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}

struct Cursor<'a, 'de> { de: &'a mut Deserializer<'de>, remaining: usize }

impl<'a, 'de> SeqAccess<'de> for Cursor<'a, 'de> {
    type Error = Error;
    fn next_element_seed<T: de::DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        if self.remaining == 0 { return Ok(None); }
        self.remaining -= 1;
        seed.deserialize(&mut *self.de).map(Some)
    }
    fn size_hint(&self) -> Option<usize> { Some(self.remaining) }
}

impl<'a, 'de> MapAccess<'de> for Cursor<'a, 'de> {
    type Error = Error;
    fn next_key_seed<K: de::DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        if self.remaining == 0 { return Ok(None); }
        self.remaining -= 1;
        seed.deserialize(&mut *self.de).map(Some)
    }
    fn next_value_seed<V: de::DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        seed.deserialize(&mut *self.de)
    }
    fn size_hint(&self) -> Option<usize> { Some(self.remaining) }
}

struct EnumCursor<'a, 'de> { de: &'a mut Deserializer<'de> }
impl<'a, 'de> de::EnumAccess<'de> for EnumCursor<'a, 'de> {
    type Error = Error;
    type Variant = Self;
    fn variant_seed<V: de::DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self::Variant)> {
        Ok((seed.deserialize(&mut *self.de)?, self))
    }
}
impl<'a, 'de> de::VariantAccess<'de> for EnumCursor<'a, 'de> {
    type Error = Error;
    fn unit_variant(self) -> Result<()> { de::Deserialize::deserialize(&mut *self.de) }
    fn newtype_variant_seed<T: de::DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> { seed.deserialize(&mut *self.de) }
    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value> { de::Deserializer::deserialize_seq(&mut *self.de, visitor) }
    fn struct_variant<V: Visitor<'de>>(self, _: &'static [&'static str], visitor: V) -> Result<V::Value> { de::Deserializer::deserialize_map(&mut *self.de, visitor) }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn enc<T: Serialize>(v: &T) -> Vec<u8> {
        to_vec(v).unwrap()
    }

    #[test]
    fn golden_encode_scalars() {
        assert_eq!(enc(&0u64), vec![0x00]);
        assert_eq!(enc(&127u64), vec![0x7f]);
        assert_eq!(enc(&128u64), vec![0xcc, 0x80]);
        assert_eq!(enc(&256u64), vec![0xcd, 0x01, 0x00]);
        assert_eq!(enc(&65536u64), vec![0xce, 0x00, 0x01, 0x00, 0x00]);
        assert_eq!(enc(&-1i64), vec![0xff]);
        assert_eq!(enc(&-32i64), vec![0xe0]);
        assert_eq!(enc(&-33i64), vec![0xd0, 0xdf]);
        assert_eq!(enc(&-129i64), vec![0xd1, 0xff, 0x7f]);
        assert_eq!(enc(&true), vec![0xc3]);
        assert_eq!(enc(&false), vec![0xc2]);
        assert_eq!(enc(&()), vec![0xc0]);
        assert_eq!(enc(&None::<u64>), vec![0xc0]);
        assert_eq!(enc(&Some(3u64)), vec![0x03]);
        assert_eq!(enc(&1.5f64), vec![0xcb, 0x3f, 0xf8, 0, 0, 0, 0, 0, 0]);
        assert_eq!(enc(&1.5f32), vec![0xca, 0x3f, 0xc0, 0, 0]);
    }

    #[test]
    fn golden_encode_strings_bytes_containers() {
        assert_eq!(enc(&"hi"), vec![0xa2, b'h', b'i']);
        let s32 = "a".repeat(32);
        let mut expect = vec![0xd9, 32];
        expect.extend_from_slice(s32.as_bytes());
        assert_eq!(enc(&s32), expect);
        assert_eq!(enc(&vec![1u64, 2, 3]), vec![0x93, 0x01, 0x02, 0x03]);
        // Plain Vec<u8> encodes as an integer array, NOT bin (wire compat pin).
        assert_eq!(enc(&vec![7u8, 8]), vec![0x92, 0x07, 0x08]);
        assert_eq!(enc(&MsgBytes(vec![b'h', b'i'])), vec![0xc4, 0x02, b'h', b'i']);
        let map = BTreeMap::from([("a".to_string(), 1i64)]);
        assert_eq!(enc(&map), vec![0x81, 0xa1, b'a', 0x01]);
    }

    #[test]
    fn golden_decode_vectors() {
        assert_eq!(from_slice::<u64>(&[0xcd, 0x01, 0x00]).unwrap(), 256);
        assert_eq!(from_slice::<i64>(&[0xd0, 0x9c]).unwrap(), -100);
        assert_eq!(from_slice::<String>(&[0xa2, b'h', b'i']).unwrap(), "hi");
        assert_eq!(
            from_slice::<MsgBytes>(&[0xc4, 0x02, b'h', b'i']).unwrap(),
            MsgBytes(vec![b'h', b'i'])
        );
        let map: BTreeMap<String, i64> = from_slice(&[0x81, 0xa1, b'a', 0x01]).unwrap();
        assert_eq!(map, BTreeMap::from([("a".to_string(), 1)]));
        let v: Vec<u64> = from_slice(&[0x93, 0x01, 0x02, 0x03]).unwrap();
        assert_eq!(v, vec![1, 2, 3]);
    }

    #[test]
    fn decode_rejects_trailing_and_truncated() {
        assert!(from_slice::<u64>(&[0x01, 0x02]).is_err());
        assert!(from_slice::<String>(&[0xa5, b'h', b'i']).is_err());
        assert!(from_slice::<u64>(&[0xcd, 0x01]).is_err());
    }

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    enum ProbeEnum {
        Unit,
        Num(u64),
        Pair { x: u64, y: String },
    }

    #[test]
    fn enum_external_tagging_roundtrip_and_golden() {
        assert_eq!(enc(&ProbeEnum::Num(3)), vec![0x81, 0xa3, b'N', b'u', b'm', 0x03]);
        for value in [
            ProbeEnum::Unit,
            ProbeEnum::Num(7),
            ProbeEnum::Pair { x: 1, y: "z".into() },
        ] {
            let bytes = enc(&value);
            assert_eq!(from_slice::<ProbeEnum>(&bytes).unwrap(), value);
        }
    }

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct ProbeFrame {
        kind: String,
        payload: MsgBytes,
        count: u64,
    }

    #[test]
    fn framed_layout_and_roundtrip() {
        let value = ProbeFrame { kind: "ping".into(), payload: MsgBytes(vec![9, 9]), count: 42 };
        let framed = to_framed_vec(*b"ZIMP", 4096, &value).unwrap();
        assert_eq!(&framed[..4], b"ZIMP");
        let len = u32::from_le_bytes(framed[4..8].try_into().unwrap()) as usize;
        assert_eq!(len, framed.len() - 8);
        assert_eq!(from_slice::<ProbeFrame>(&framed[8..]).unwrap(), value);
    }
}
