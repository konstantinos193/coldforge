//! A small JSON reader for props and action replies, in place of `serde_json` in the browser.
//!
//! Islands download their code, and `serde_json`'s reader, its `Value` and its error messages
//! cost more than the rest of the runtime. This one reads RFC 8259 JSON into any
//! `Deserialize` type, as `serde_json::from_str` does for what the server writes, with errors
//! that are fixed strings. Floats go through the browser's `parseFloat`, so the wasm carries no
//! float parser of its own.
//!
//! The server builds it for tests only, to check it against `serde_json`.

use std::fmt;

use serde::de::{
    self, DeserializeOwned, DeserializeSeed, EnumAccess, Expected, MapAccess, SeqAccess,
    Unexpected, VariantAccess, Visitor,
};
use serde::forward_to_deserialize_any;

/// Arrays and objects may nest up to one less than this, as in `serde_json`.
const MAX_DEPTH: u32 = 128;

/// Read `input` as one JSON value of type `T`.
pub(crate) fn from_str<T: DeserializeOwned>(input: &str) -> Result<T, Error> {
    let mut reader = Reader {
        input: input.as_bytes(),
        text: input,
        pos: 0,
        depth: 0,
    };
    let value = T::deserialize(&mut reader)?;
    reader.skip_whitespace();
    if reader.pos == reader.input.len() {
        Ok(value)
    } else {
        Err(Error::new("trailing characters after the value"))
    }
}

/// Why the JSON could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Error {
    message: &'static str,
    /// The field or variant the message is about, when serde names one.
    name: Option<&'static str>,
}

impl Error {
    fn new(message: &'static str) -> Self {
        Self {
            message,
            name: None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)?;
        if let Some(name) = self.name {
            f.write_str(" `")?;
            f.write_str(name)?;
            f.write_str("`")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

impl de::Error for Error {
    // Messages are fixed strings: formatting serde's would bring `core::fmt` into the wasm for
    // errors that only reach the console.
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self::new("the JSON does not match the type")
    }

    fn invalid_type(_: Unexpected<'_>, _: &dyn Expected) -> Self {
        Self::new("a value has the wrong type")
    }

    fn invalid_value(_: Unexpected<'_>, _: &dyn Expected) -> Self {
        Self::new("a value is out of range")
    }

    fn invalid_length(_: usize, _: &dyn Expected) -> Self {
        Self::new("a list has the wrong length")
    }

    fn unknown_variant(_: &str, _: &'static [&'static str]) -> Self {
        Self::new("unknown variant")
    }

    fn unknown_field(_: &str, _: &'static [&'static str]) -> Self {
        Self::new("unknown field")
    }

    fn missing_field(field: &'static str) -> Self {
        Self {
            message: "missing field",
            name: Some(field),
        }
    }

    fn duplicate_field(field: &'static str) -> Self {
        Self {
            message: "duplicate field",
            name: Some(field),
        }
    }
}

struct Reader<'a> {
    input: &'a [u8],
    /// The same bytes, as text: strings without escapes are borrowed from it.
    text: &'a str,
    pos: usize,
    depth: u32,
}

/// A JSON number, as precisely as it can be held.
enum Number {
    Unsigned(u64),
    Signed(i64),
    Float(f64),
}

/// A string, borrowed when it has no escapes.
enum Text<'a> {
    Borrowed(&'a str),
    Owned(String),
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn skip_whitespace(&mut self) {
        while let Some(b' ' | b'\n' | b'\r' | b'\t') = self.peek() {
            self.pos += 1;
        }
    }

    /// The next byte that is not whitespace, not consumed.
    fn peek_token(&mut self) -> Result<u8, Error> {
        self.skip_whitespace();
        self.peek()
            .ok_or_else(|| Error::new("unexpected end of the JSON"))
    }

    fn expect(&mut self, byte: u8, message: &'static str) -> Result<(), Error> {
        if self.peek_token()? == byte {
            self.pos += 1;
            Ok(())
        } else {
            Err(Error::new(message))
        }
    }

    /// The text from `start` to the cursor. Both sit next to ASCII bytes, so `get` always
    /// succeeds; unlike indexing, it brings no panic message into the wasm.
    fn slice(&self, start: usize) -> Result<&'a str, Error> {
        self.text
            .get(start..self.pos)
            .ok_or_else(|| Error::new("invalid string"))
    }

    fn rest(&self) -> &'a [u8] {
        self.input.get(self.pos..).unwrap_or_default()
    }

    fn keyword(&mut self, word: &'static [u8]) -> Result<(), Error> {
        if self.rest().starts_with(word) {
            self.pos += word.len();
            Ok(())
        } else {
            Err(Error::new("expected a value"))
        }
    }

    fn enter(&mut self) -> Result<(), Error> {
        self.depth += 1;
        if self.depth >= MAX_DEPTH {
            return Err(Error::new("the JSON nests too deeply"));
        }
        self.pos += 1;
        Ok(())
    }

    /// The string starting at the `"` under the cursor.
    fn string(&mut self) -> Result<Text<'a>, Error> {
        self.pos += 1;
        let start = self.pos;
        let mut owned: Option<String> = None;
        let mut run = start;
        loop {
            let Some(byte) = self.peek() else {
                return Err(Error::new("a string is not closed"));
            };
            match byte {
                b'"' => {
                    let tail = self.slice(run)?;
                    self.pos += 1;
                    return Ok(match owned {
                        None => Text::Borrowed(tail),
                        Some(mut text) => {
                            text.push_str(tail);
                            Text::Owned(text)
                        }
                    });
                }
                b'\\' => {
                    let text = owned.get_or_insert_with(String::new);
                    text.push_str(self.slice(run)?);
                    self.pos += 1;
                    let escaped = self
                        .peek()
                        .ok_or_else(|| Error::new("a string is not closed"))?;
                    self.pos += 1;
                    match escaped {
                        b'"' => text.push('"'),
                        b'\\' => text.push('\\'),
                        b'/' => text.push('/'),
                        b'b' => text.push('\u{8}'),
                        b'f' => text.push('\u{c}'),
                        b'n' => text.push('\n'),
                        b'r' => text.push('\r'),
                        b't' => text.push('\t'),
                        b'u' => {
                            let c = self.unicode_escape()?;
                            text.push(c);
                        }
                        _ => return Err(Error::new("invalid escape in a string")),
                    }
                    run = self.pos;
                }
                0..=0x1f => return Err(Error::new("control character in a string")),
                _ => self.pos += 1,
            }
        }
    }

    /// The character of a `\uXXXX` escape whose `\u` was just read, joining surrogate pairs.
    fn unicode_escape(&mut self) -> Result<char, Error> {
        let first = self.hex4()?;
        let code = match first {
            0xd800..=0xdbff => {
                if !self.rest().starts_with(b"\\u") {
                    return Err(Error::new("lone surrogate in a string"));
                }
                self.pos += 2;
                let second = self.hex4()?;
                if !(0xdc00..=0xdfff).contains(&second) {
                    return Err(Error::new("lone surrogate in a string"));
                }
                0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
            }
            0xdc00..=0xdfff => return Err(Error::new("lone surrogate in a string")),
            code => code,
        };
        char::from_u32(code).ok_or_else(|| Error::new("invalid escape in a string"))
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        let mut code = 0;
        for _ in 0..4 {
            let digit = match self.peek() {
                Some(b @ b'0'..=b'9') => b - b'0',
                Some(b @ b'a'..=b'f') => b - b'a' + 10,
                Some(b @ b'A'..=b'F') => b - b'A' + 10,
                _ => return Err(Error::new("invalid escape in a string")),
            };
            code = code * 16 + u32::from(digit);
            self.pos += 1;
        }
        Ok(code)
    }

    /// The number under the cursor: `-? (0 | [1-9][0-9]*) (.[0-9]+)? ([eE][+-]?[0-9]+)?`.
    fn number(&mut self) -> Result<Number, Error> {
        let start = self.pos;
        let negative = self.peek() == Some(b'-');
        if negative {
            self.pos += 1;
        }
        let digits = self.pos;
        let mut magnitude: Option<u64> = Some(0);
        while let Some(b @ b'0'..=b'9') = self.peek() {
            magnitude = magnitude
                .and_then(|m| m.checked_mul(10))
                .and_then(|m| m.checked_add(u64::from(b - b'0')));
            self.pos += 1;
        }
        let integer = self.input.get(digits..self.pos).unwrap_or_default();
        if integer.is_empty() || (integer.len() > 1 && integer.first() == Some(&b'0')) {
            return Err(Error::new("invalid number"));
        }
        let mut float = false;
        if self.peek() == Some(b'.') {
            self.pos += 1;
            float = true;
            self.digits()?;
        }
        if let Some(b'e' | b'E') = self.peek() {
            self.pos += 1;
            float = true;
            if let Some(b'+' | b'-') = self.peek() {
                self.pos += 1;
            }
            self.digits()?;
        }
        match (float, magnitude, negative) {
            (false, Some(m), false) => Ok(Number::Unsigned(m)),
            // `-0` is a float, as `serde_json` reads it.
            (false, Some(m), true) if m != 0 && m <= i64::MIN.unsigned_abs() => {
                Ok(Number::Signed(0_i64.wrapping_sub_unsigned(m)))
            }
            _ => parse_float(self.slice(start)?).map(Number::Float),
        }
    }

    /// For `i128` and `u128`: an integer is read in full, so values past 64 bits do not turn
    /// into floats. Anything else is read as [`deserialize_any`] would, and the visitor says
    /// whether it fits. Generic, so an app without 128-bit props carries none of this.
    ///
    /// [`deserialize_any`]: de::Deserializer::deserialize_any
    fn wide_integer<V: Visitor<'a>>(&mut self, visitor: V) -> Result<V::Value, Error> {
        if !matches!(self.peek_token()?, b'-' | b'0'..=b'9') {
            return de::Deserializer::deserialize_any(self, visitor);
        }
        let start = self.pos;
        let number = self.number()?;
        let literal = self.slice(start)?;
        if !literal.contains(['.', 'e', 'E']) {
            if let Ok(n) = literal.parse::<u128>() {
                return visitor.visit_u128(n);
            }
            if let Ok(n) = literal.parse::<i128>() {
                return visitor.visit_i128(n);
            }
        }
        match number {
            Number::Unsigned(n) => visitor.visit_u64(n),
            Number::Signed(n) => visitor.visit_i64(n),
            Number::Float(n) => visitor.visit_f64(n),
        }
    }

    fn digits(&mut self) -> Result<(), Error> {
        let start = self.pos;
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
        }
        if self.pos == start {
            Err(Error::new("invalid number"))
        } else {
            Ok(())
        }
    }
}

/// A number literal that has a fraction or an exponent, or does not fit in 64 bits.
#[cfg(target_arch = "wasm32")]
fn parse_float(literal: &str) -> Result<f64, Error> {
    // The literal is valid JSON, which `parseFloat` reads whole and rounds correctly.
    finite(js_sys::Number::parse_float(literal))
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_float(literal: &str) -> Result<f64, Error> {
    literal
        .parse()
        .map_err(|_| Error::new("invalid number"))
        .and_then(finite)
}

fn finite(value: f64) -> Result<f64, Error> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::new("number out of range"))
    }
}

impl<'de> de::Deserializer<'de> for &mut Reader<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.peek_token()? {
            b'n' => {
                self.keyword(b"null")?;
                visitor.visit_unit()
            }
            b't' => {
                self.keyword(b"true")?;
                visitor.visit_bool(true)
            }
            b'f' => {
                self.keyword(b"false")?;
                visitor.visit_bool(false)
            }
            b'"' => match self.string()? {
                Text::Borrowed(text) => visitor.visit_borrowed_str(text),
                Text::Owned(text) => visitor.visit_string(text),
            },
            b'-' | b'0'..=b'9' => match self.number()? {
                Number::Unsigned(n) => visitor.visit_u64(n),
                Number::Signed(n) => visitor.visit_i64(n),
                Number::Float(n) => visitor.visit_f64(n),
            },
            b'[' => {
                self.enter()?;
                let value = visitor.visit_seq(List {
                    reader: self,
                    first: true,
                })?;
                self.expect(b']', "expected `,` or `]`")?;
                self.depth -= 1;
                Ok(value)
            }
            b'{' => {
                self.enter()?;
                let value = visitor.visit_map(Object {
                    reader: self,
                    first: true,
                })?;
                self.expect(b'}', "expected `,` or `}`")?;
                self.depth -= 1;
                Ok(value)
            }
            _ => Err(Error::new("expected a value")),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        if self.peek_token()? == b'n' {
            self.keyword(b"null")?;
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    /// `"Variant"` for a unit variant, `{"Variant": content}` for the others, as `serde_json`
    /// writes them.
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.peek_token()? {
            b'"' => visitor.visit_enum(Variant {
                reader: self,
                content: false,
            }),
            b'{' => {
                self.enter()?;
                let value = visitor.visit_enum(Variant {
                    reader: &mut *self,
                    content: true,
                })?;
                self.expect(b'}', "expected `}` after a variant")?;
                self.depth -= 1;
                Ok(value)
            }
            _ => Err(Error::new("a value has the wrong type")),
        }
    }

    fn deserialize_i128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.wide_integer(visitor)
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.wide_integer(visitor)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf
        unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

struct List<'r, 'de> {
    reader: &'r mut Reader<'de>,
    first: bool,
}

impl<'de> SeqAccess<'de> for List<'_, 'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        if self.reader.peek_token()? == b']' {
            return Ok(None);
        }
        if !std::mem::take(&mut self.first) {
            self.reader.expect(b',', "expected `,` or `]`")?;
        }
        seed.deserialize(&mut *self.reader).map(Some)
    }
}

struct Object<'r, 'de> {
    reader: &'r mut Reader<'de>,
    first: bool,
}

impl<'de> MapAccess<'de> for Object<'_, 'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        if self.reader.peek_token()? == b'}' {
            return Ok(None);
        }
        if !std::mem::take(&mut self.first) {
            self.reader.expect(b',', "expected `,` or `}`")?;
        }
        if self.reader.peek_token()? != b'"' {
            return Err(Error::new("an object key is not a string"));
        }
        let key = self.reader.string()?;
        self.reader.expect(b':', "expected `:`")?;
        seed.deserialize(Key(key)).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        seed.deserialize(&mut *self.reader)
    }
}

/// An object key. Maps with number or boolean keys are written with the key as a string
/// (`{"1": ...}`, `{"true": ...}`), so those types read it back from there.
struct Key<'de>(Text<'de>);

impl Key<'_> {
    fn as_str(&self) -> &str {
        match &self.0 {
            Text::Borrowed(text) => text,
            Text::Owned(text) => text,
        }
    }
}

macro_rules! number_key {
    ($($method:ident => $visit:ident: $t:ty,)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            match self.as_str().parse::<$t>() {
                Ok(n) => visitor.$visit(n),
                Err(_) => Err(Error::new("a map key is not a number")),
            }
        }
    )*};
}

impl<'de> de::Deserializer<'de> for Key<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Text::Borrowed(text) => visitor.visit_borrowed_str(text),
            Text::Owned(text) => visitor.visit_string(text),
        }
    }

    number_key! {
        deserialize_i8 => visit_i8: i8,
        deserialize_i16 => visit_i16: i16,
        deserialize_i32 => visit_i32: i32,
        deserialize_i64 => visit_i64: i64,
        deserialize_u8 => visit_u8: u8,
        deserialize_u16 => visit_u16: u16,
        deserialize_u32 => visit_u32: u32,
        deserialize_u64 => visit_u64: u64,
        deserialize_i128 => visit_i128: i128,
        deserialize_u128 => visit_u128: u128,
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.as_str() {
            "true" => visitor.visit_bool(true),
            "false" => visitor.visit_bool(false),
            _ => Err(Error::new("a map key is not a boolean")),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_enum(UnitVariant(self))
    }

    forward_to_deserialize_any! {
        f32 f64 char str string bytes byte_buf option unit unit_struct seq tuple
        tuple_struct map struct identifier ignored_any
    }
}

/// An enum variant: its name, then for `{"Variant": content}` the content.
struct Variant<'r, 'de> {
    reader: &'r mut Reader<'de>,
    content: bool,
}

impl<'r, 'de> EnumAccess<'de> for Variant<'r, 'de> {
    type Error = Error;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self), Error> {
        if self.reader.peek_token()? != b'"' {
            return Err(Error::new("a value has the wrong type"));
        }
        let name = self.reader.string()?;
        let value = seed.deserialize(Key(name))?;
        if self.content {
            self.reader.expect(b':', "expected `:`")?;
        }
        Ok((value, self))
    }
}

impl<'de> VariantAccess<'de> for Variant<'_, 'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        if self.content {
            de::Deserialize::deserialize(&mut *self.reader)
        } else {
            Ok(())
        }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        if !self.content {
            return Err(Error::new("a value has the wrong type"));
        }
        seed.deserialize(&mut *self.reader)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Error> {
        if !self.content {
            return Err(Error::new("a value has the wrong type"));
        }
        de::Deserializer::deserialize_seq(&mut *self.reader, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        if !self.content {
            return Err(Error::new("a value has the wrong type"));
        }
        de::Deserializer::deserialize_map(&mut *self.reader, visitor)
    }
}

/// A unit variant named by a map key.
struct UnitVariant<'de>(Key<'de>);

impl<'de> EnumAccess<'de> for UnitVariant<'de> {
    type Error = Error;
    type Variant = UnitOnly;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, UnitOnly), Error> {
        Ok((seed.deserialize(self.0)?, UnitOnly))
    }
}

struct UnitOnly;

impl<'de> VariantAccess<'de> for UnitOnly {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, _seed: T) -> Result<T::Value, Error> {
        Err(Error::new("a map key is not a unit variant"))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, _visitor: V) -> Result<V::Value, Error> {
        Err(Error::new("a map key is not a unit variant"))
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        _visitor: V,
    ) -> Result<V::Value, Error> {
        Err(Error::new("a map key is not a unit variant"))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use std::collections::{BTreeMap, HashMap};

    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    use super::*;

    /// Read `input` with both readers into `serde_json::Value`: they must agree.
    fn same_as_serde_json(input: &str) {
        let ours = from_str::<Value>(input);
        let theirs = serde_json::from_str::<Value>(input);
        match (ours, theirs) {
            (Ok(ours), Ok(theirs)) => assert_eq!(ours, theirs, "{input}"),
            (Err(_), Err(_)) => {}
            (ours, theirs) => panic!("{input}: ours {ours:?}, serde_json {theirs:?}"),
        }
    }

    #[test]
    fn reads_json_as_serde_json_does() {
        for input in [
            "null",
            " true ",
            "false",
            "0",
            "-0",
            "7",
            "-7",
            "18446744073709551615",
            "18446744073709551616",
            "-9223372036854775808",
            "-9223372036854775809",
            "0.1",
            "-2.5e-3",
            "1E400",
            "1e+21",
            "123456789012345678901234567890",
            r#""""#,
            r#""plain""#,
            r#""\"\\\/\b\f\n\r\t""#,
            r#""é é € 😀 😀""#,
            r#""a\u0000b""#,
            "[]",
            "[1, [2, [3]], {}]",
            r#"{"a": 1, "b": [true, null], "c": {"d": "e"}}"#,
            r#"{"dup": 1, "dup": 2}"#,
            "\t\r\n [ 1 , 2 ] \n",
            // Invalid: both refuse.
            "",
            " ",
            "nul",
            "tru",
            "01",
            "1.",
            ".5",
            "-",
            "+1",
            "1e",
            "1e+",
            "--1",
            "[1,]",
            "[1 2]",
            "[",
            "]",
            r#"{"a":1,}"#,
            r#"{"a" 1}"#,
            "{a:1}",
            "{1:1}",
            r#"{"a":1"#,
            r#""unclosed"#,
            r#""\x""#,
            r#""\u12""#,
            r#""\ud83d""#,
            r#""\ud83dA""#,
            r#""\ude00""#,
            "\"tab\there\"",
            "1 2",
            "[] []",
            "nullx",
        ] {
            same_as_serde_json(input);
        }
    }

    #[test]
    fn nesting_is_limited() {
        same_as_serde_json(&format!("{}{}", "[".repeat(128), "]".repeat(128)));
        same_as_serde_json(&format!("{}{}", "[".repeat(129), "]".repeat(129)));
        assert!(from_str::<Value>(&"[".repeat(100_000)).is_err());
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    enum Mode {
        Off,
        Level(u8),
        Pair(i32, String),
        Range { from: f64, to: f64 },
    }

    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
    enum Day {
        Mon,
        Tue,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Id(u64);

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Props {
        start: i32,
        label: String,
        ratio: f64,
        small: f32,
        big: u64,
        ok: bool,
        letter: char,
        id: Id,
        missing: Option<String>,
        present: Option<Vec<u8>>,
        modes: Vec<Mode>,
        pair: (u16, String),
        nothing: (),
        by_name: BTreeMap<String, i64>,
        by_number: HashMap<u32, String>,
        by_day: BTreeMap<Day, bool>,
        #[serde(default)]
        defaulted: Vec<String>,
    }

    #[test]
    fn props_written_by_the_server_read_back() {
        let props = Props {
            start: -3,
            label: "Ada & \"co\" <\u{1F600}>\n\u{7}".into(),
            ratio: 0.1,
            small: 1.5,
            big: u64::MAX,
            ok: true,
            letter: 'é',
            id: Id(42),
            missing: None,
            present: Some(vec![0, 255]),
            modes: vec![
                Mode::Off,
                Mode::Level(9),
                Mode::Pair(-1, "x".into()),
                Mode::Range {
                    from: -1.25,
                    to: 1e300,
                },
            ],
            pair: (7, "seven".into()),
            nothing: (),
            by_name: [("a".into(), -1), ("b\"".into(), i64::MIN)].into(),
            by_number: [(1, "one".into()), (u32::MAX, "max".into())].into(),
            by_day: [(Day::Mon, true), (Day::Tue, false)].into(),
            defaulted: Vec::new(),
        };
        let mut json = serde_json::to_value(&props).unwrap();
        json.as_object_mut().unwrap().remove("defaulted");
        for text in [
            json.to_string(),
            serde_json::to_string_pretty(&json).unwrap(),
        ] {
            assert_eq!(from_str::<Props>(&text).unwrap(), props);
        }
        // Unknown fields are ignored, as by serde_json.
        assert_eq!(from_str::<Id>("42").unwrap(), Id(42));
        let extra = r#"{"location":null,"unknown":[1,{"x":2}]}"#;
        assert_eq!(
            from_str::<crate::Done>(extra).unwrap(),
            crate::Done::default()
        );
    }

    /// Issue #72: 128-bit integers round-trip on both sides of the 64-bit limits.
    #[test]
    fn wide_integers_read_back_exactly() {
        let unsigned = [
            0,
            1,
            u128::from(u64::MAX),
            u128::from(u64::MAX) + 1,
            u128::MAX - 1,
            u128::MAX,
        ];
        for n in unsigned {
            let text = serde_json::to_string(&n).unwrap();
            assert_eq!(from_str::<u128>(&text).unwrap(), n, "{text}");
        }
        let signed = [
            i128::MIN,
            i128::MIN + 1,
            i128::from(i64::MIN) - 1,
            i128::from(i64::MIN),
            -1,
            0,
            i128::from(i64::MAX),
            i128::from(i64::MAX) + 1,
            i128::from(u64::MAX) + 1,
            i128::MAX,
        ];
        for n in signed {
            let text = serde_json::to_string(&n).unwrap();
            assert_eq!(from_str::<i128>(&text).unwrap(), n, "{text}");
        }

        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Wide {
            total: u128,
            balance: i128,
            list: Vec<i128>,
        }
        let wide = Wide {
            total: u128::MAX,
            balance: i128::MIN,
            list: vec![i128::MAX, -5, 7],
        };
        let text = serde_json::to_string(&wide).unwrap();
        assert_eq!(from_str::<Wide>(&text).unwrap(), wide);

        // Out of range, negative into unsigned, and floats are still refused.
        assert!(from_str::<u128>("340282366920938463463374607431768211456").is_err());
        assert!(from_str::<i128>("-170141183460469231731687303715884105729").is_err());
        assert!(from_str::<u128>("-1").is_err());
        assert!(from_str::<u128>("1.5").is_err());
        assert!(from_str::<i128>("1e3").is_err());
        assert!(from_str::<u128>("\"1\"").is_err());
    }

    /// Issue #73: map keys of every type serde_json writes as strings read back.
    #[test]
    fn boolean_and_wide_map_keys_read_back() {
        let flags = BTreeMap::from([(true, 10_u8), (false, 0_u8)]);
        let text = serde_json::to_string(&flags).unwrap();
        assert_eq!(from_str::<BTreeMap<bool, u8>>(&text).unwrap(), flags);

        let wide = BTreeMap::from([(u128::MAX, 10_u8), (0, 1)]);
        let text = serde_json::to_string(&wide).unwrap();
        assert_eq!(from_str::<BTreeMap<u128, u8>>(&text).unwrap(), wide);

        let signed = BTreeMap::from([(i128::MIN, 'a'), (i128::MAX, 'b')]);
        let text = serde_json::to_string(&signed).unwrap();
        assert_eq!(from_str::<BTreeMap<i128, char>>(&text).unwrap(), signed);

        assert!(from_str::<BTreeMap<bool, u8>>(r#"{"yes":1}"#).is_err());
        assert!(from_str::<BTreeMap<u128, u8>>(r#"{"-1":1}"#).is_err());
    }

    #[test]
    fn errors_say_what_is_wrong() {
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Counter {
            start: i32,
        }
        let error = from_str::<Counter>("{}").unwrap_err();
        assert_eq!(error.to_string(), "missing field `start`");
        let error = from_str::<Counter>(r#"{"start":"1"}"#).unwrap_err();
        assert_eq!(error.to_string(), "a value has the wrong type");
        let error = from_str::<Counter>(r#"{"start":3000000000}"#).unwrap_err();
        assert_eq!(error.to_string(), "a value is out of range");
        assert!(from_str::<Mode>(r#""Other""#).is_err());
        assert!(from_str::<Mode>(r#""Level""#).is_err());
        assert!(from_str::<Mode>(r#"{"Off":null}"#).is_ok());
        assert!(from_str::<Mode>(r#"{"Level":1,"Off":null}"#).is_err());
        assert!(from_str::<HashMap<u32, String>>(r#"{"x":"y"}"#).is_err());
        assert!(from_str::<(u8, u8)>("[1,2,3]").is_err());
    }
}
