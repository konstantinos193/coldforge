//! An action's input as form fields, without building a JSON value first.
//!
//! `serde_urlencoded` on the server reads the fields back, so the input is a struct (or a map)
//! of text, numbers and booleans; `None` leaves a field out.

use std::fmt;

use serde::ser::{self, Impossible, Serialize, Serializer};

/// `input` as `(name, value)` pairs, in the order it serializes them.
pub(crate) fn fields<I: Serialize + ?Sized>(input: &I) -> Result<Vec<(String, String)>, Error> {
    input.serialize(Top)
}

/// Why the input cannot travel as form fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Error(pub(crate) String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl ser::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

fn not_a_struct() -> Error {
    Error("an action's input is a struct with named fields".to_owned())
}

fn not_one_value(name: &str) -> Error {
    Error(
        [
            "`",
            name,
            "` is a list or a struct, and a form field holds one value",
        ]
        .concat(),
    )
}

/// The input itself: a struct or a map.
struct Top;

macro_rules! refuse {
    ($error:expr; $($method:ident($($arg:ty),*) -> $ok:ty;)*) => {$(
        fn $method(self, $(_: $arg),*) -> Result<$ok, Error> {
            Err($error)
        }
    )*};
}

impl Serializer for Top {
    type Ok = Vec<(String, String)>;
    type Error = Error;
    type SerializeSeq = Impossible<Self::Ok, Error>;
    type SerializeTuple = Impossible<Self::Ok, Error>;
    type SerializeTupleStruct = Impossible<Self::Ok, Error>;
    type SerializeTupleVariant = Impossible<Self::Ok, Error>;
    type SerializeMap = Fields;
    type SerializeStruct = Fields;
    type SerializeStructVariant = Impossible<Self::Ok, Error>;

    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<Fields, Error> {
        Ok(Fields::with_capacity(len))
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Fields, Error> {
        Ok(Fields::with_capacity(len.unwrap_or(0)))
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Error> {
        value.serialize(self)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Self::Ok, Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<Self::Ok, Error> {
        Err(not_a_struct())
    }

    refuse! { not_a_struct();
        serialize_bool(bool) -> Self::Ok;
        serialize_i8(i8) -> Self::Ok;
        serialize_i16(i16) -> Self::Ok;
        serialize_i32(i32) -> Self::Ok;
        serialize_i64(i64) -> Self::Ok;
        serialize_u8(u8) -> Self::Ok;
        serialize_u16(u16) -> Self::Ok;
        serialize_u32(u32) -> Self::Ok;
        serialize_u64(u64) -> Self::Ok;
        serialize_f32(f32) -> Self::Ok;
        serialize_f64(f64) -> Self::Ok;
        serialize_char(char) -> Self::Ok;
        serialize_str(&str) -> Self::Ok;
        serialize_bytes(&[u8]) -> Self::Ok;
        serialize_none() -> Self::Ok;
        serialize_unit() -> Self::Ok;
        serialize_unit_struct(&'static str) -> Self::Ok;
        serialize_unit_variant(&'static str, u32, &'static str) -> Self::Ok;
        serialize_seq(Option<usize>) -> Self::SerializeSeq;
        serialize_tuple(usize) -> Self::SerializeTuple;
        serialize_tuple_struct(&'static str, usize) -> Self::SerializeTupleStruct;
        serialize_tuple_variant(&'static str, u32, &'static str, usize) -> Self::SerializeTupleVariant;
        serialize_struct_variant(&'static str, u32, &'static str, usize) -> Self::SerializeStructVariant;
    }
}

/// The fields collected so far.
struct Fields {
    fields: Vec<(String, String)>,
    /// A map's key, until its value comes.
    key: Option<String>,
}

impl Fields {
    fn with_capacity(len: usize) -> Self {
        Self {
            fields: Vec::with_capacity(len),
            key: None,
        }
    }

    fn push<T: Serialize + ?Sized>(&mut self, name: String, value: &T) -> Result<(), Error> {
        match value.serialize(Field) {
            Ok(Some(value)) => self.fields.push((name, value)),
            Ok(None) => {}
            Err(Nested) => return Err(not_one_value(&name)),
        }
        Ok(())
    }
}

impl ser::SerializeStruct for Fields {
    type Ok = Vec<(String, String)>;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        name: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        self.push(name.to_owned(), value)
    }

    fn end(self) -> Result<Self::Ok, Error> {
        Ok(self.fields)
    }
}

impl ser::SerializeMap for Fields {
    type Ok = Vec<(String, String)>;
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Error> {
        match key.serialize(Field) {
            Ok(Some(key)) => {
                self.key = Some(key);
                Ok(())
            }
            _ => Err(Error("a form field's name is text".to_owned())),
        }
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        let name = self.key.take().unwrap_or_default();
        self.push(name, value)
    }

    fn end(self) -> Result<Self::Ok, Error> {
        Ok(self.fields)
    }
}

/// One field's value: its text, or `None` to leave the field out.
struct Field;

/// The value is a list or a struct. The field's name goes into the error later.
struct Nested;

impl fmt::Debug for Nested {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Nested")
    }
}

impl fmt::Display for Nested {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a form field holds one value")
    }
}

impl std::error::Error for Nested {}

impl ser::Error for Nested {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self
    }
}

macro_rules! integer {
    ($($method:ident($t:ty),)*) => {$(
        fn $method(self, value: $t) -> Result<Option<String>, Nested> {
            Ok(Some(value.to_string()))
        }
    )*};
}

macro_rules! nested {
    ($($method:ident($($arg:ty),*) -> $ok:ty;)*) => {$(
        fn $method(self, $(_: $arg),*) -> Result<$ok, Nested> {
            Err(Nested)
        }
    )*};
}

impl Serializer for Field {
    type Ok = Option<String>;
    type Error = Nested;
    type SerializeSeq = Impossible<Self::Ok, Nested>;
    type SerializeTuple = Impossible<Self::Ok, Nested>;
    type SerializeTupleStruct = Impossible<Self::Ok, Nested>;
    type SerializeTupleVariant = Impossible<Self::Ok, Nested>;
    type SerializeMap = Impossible<Self::Ok, Nested>;
    type SerializeStruct = Impossible<Self::Ok, Nested>;
    type SerializeStructVariant = Impossible<Self::Ok, Nested>;

    fn serialize_bool(self, value: bool) -> Result<Self::Ok, Nested> {
        Ok(Some(if value { "true" } else { "false" }.to_owned()))
    }

    integer! {
        serialize_i8(i8), serialize_i16(i16), serialize_i32(i32), serialize_i64(i64),
        serialize_i128(i128), serialize_u8(u8), serialize_u16(u16), serialize_u32(u32),
        serialize_u64(u64), serialize_u128(u128),
    }

    fn serialize_f32(self, value: f32) -> Result<Self::Ok, Nested> {
        self.serialize_f64(f64::from(value))
    }

    fn serialize_f64(self, value: f64) -> Result<Self::Ok, Nested> {
        // A number that is not finite has no form field, as `serde_json` writes it as `null`.
        Ok(value.is_finite().then(|| float(value)))
    }

    fn serialize_char(self, value: char) -> Result<Self::Ok, Nested> {
        Ok(Some(value.to_string()))
    }

    fn serialize_str(self, value: &str) -> Result<Self::Ok, Nested> {
        Ok(Some(value.to_owned()))
    }

    fn serialize_none(self) -> Result<Self::Ok, Nested> {
        Ok(None)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Self::Ok, Nested> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<Self::Ok, Nested> {
        Ok(None)
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<Self::Ok, Nested> {
        Ok(None)
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Nested> {
        Ok(Some(variant.to_owned()))
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Nested> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<Self::Ok, Nested> {
        Err(Nested)
    }

    nested! {
        serialize_bytes(&[u8]) -> Self::Ok;
        serialize_seq(Option<usize>) -> Self::SerializeSeq;
        serialize_tuple(usize) -> Self::SerializeTuple;
        serialize_tuple_struct(&'static str, usize) -> Self::SerializeTupleStruct;
        serialize_tuple_variant(&'static str, u32, &'static str, usize) -> Self::SerializeTupleVariant;
        serialize_map(Option<usize>) -> Self::SerializeMap;
        serialize_struct(&'static str, usize) -> Self::SerializeStruct;
        serialize_struct_variant(&'static str, u32, &'static str, usize) -> Self::SerializeStructVariant;
    }
}

/// A finite float as text the server's `str::parse::<f64>` reads back exactly.
#[cfg(target_arch = "wasm32")]
fn float(value: f64) -> String {
    // The browser's shortest round-trip form (`0.1`, `1e+21`), so the wasm carries no float
    // printer of its own.
    js_sys::Number::from(value)
        .to_string_with_radix(10)
        .map(String::from)
        .unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
fn float(value: f64) -> String {
    value.to_string()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use std::collections::BTreeMap;

    use serde::Serialize;

    use super::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[derive(Serialize)]
    enum Size {
        Small,
    }

    #[derive(Serialize)]
    struct Note(String);

    #[derive(Serialize)]
    struct Input {
        name: String,
        count: u64,
        delta: i8,
        ratio: f64,
        tiny: f32,
        unknown: f64,
        yes: bool,
        initial: char,
        size: Size,
        note: Note,
        skipped: Option<u32>,
        given: Option<u32>,
        unit: (),
    }

    #[test]
    fn values_are_written_as_the_server_reads_them() {
        let input = Input {
            name: "Ada & <co>".into(),
            count: u64::MAX,
            delta: -5,
            ratio: 0.1,
            tiny: 0.5,
            unknown: f64::NAN,
            yes: false,
            initial: 'é',
            size: Size::Small,
            note: Note("hi".into()),
            skipped: None,
            given: Some(3),
            unit: (),
        };
        assert_eq!(
            fields(&input).unwrap(),
            pairs(&[
                ("name", "Ada & <co>"),
                ("count", "18446744073709551615"),
                ("delta", "-5"),
                ("ratio", "0.1"),
                ("tiny", "0.5"),
                ("yes", "false"),
                ("initial", "é"),
                ("size", "Small"),
                ("note", "hi"),
                ("given", "3"),
            ])
        );
        assert_eq!("0.1".parse::<f64>().unwrap(), 0.1);
    }

    #[test]
    fn maps_and_newtypes_work_too() {
        let map: BTreeMap<&str, i32> = [("b", 2), ("a", 1)].into();
        assert_eq!(fields(&map).unwrap(), pairs(&[("a", "1"), ("b", "2")]));

        #[derive(Serialize)]
        struct Wrapper(BTreeMap<&'static str, i32>);
        assert_eq!(
            fields(&Wrapper(map)).unwrap(),
            pairs(&[("a", "1"), ("b", "2")])
        );

        #[derive(Serialize)]
        struct Flat {
            name: &'static str,
            #[serde(flatten)]
            rest: BTreeMap<&'static str, bool>,
        }
        let flat = Flat {
            name: "x",
            rest: [("late", true)].into(),
        };
        assert_eq!(
            fields(&flat).unwrap(),
            pairs(&[("name", "x"), ("late", "true")])
        );
    }

    #[test]
    fn what_a_form_cannot_carry_is_refused() {
        #[derive(Serialize)]
        struct Nested {
            dates: Vec<u32>,
        }
        let error = fields(&Nested { dates: vec![1] }).unwrap_err();
        assert_eq!(
            error.0,
            "`dates` is a list or a struct, and a form field holds one value"
        );
        for refused in [
            fields(&3).unwrap_err(),
            fields("text").unwrap_err(),
            fields(&[1]).unwrap_err(),
        ] {
            assert_eq!(refused.0, "an action's input is a struct with named fields");
        }
        let keys: BTreeMap<(u8, u8), u8> = [((1, 2), 3)].into();
        assert_eq!(fields(&keys).unwrap_err().0, "a form field's name is text");
    }
}
