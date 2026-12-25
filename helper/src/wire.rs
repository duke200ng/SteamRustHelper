pub enum Field<'a> {
    Int(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32,
}

fn varint(b: &mut &[u8]) -> Option<u64> {
    let mut out = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = b.split_first()?;
        *b = rest;
        out |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(out);
        }
    }
    None
}

fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, rest) = b.split_at_checked(n)?;
    *b = rest;
    Some(head)
}

pub fn fields(mut b: &[u8]) -> Option<Vec<(u64, Field<'_>)>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let tag = varint(&mut b)?;
        let value = match tag & 7 {
            0 => Field::Int(varint(&mut b)?),
            1 => Field::Fixed64(u64::from_le_bytes(take(&mut b, 8)?.try_into().ok()?)),
            2 => {
                let n = usize::try_from(varint(&mut b)?).ok()?;
                Field::Bytes(take(&mut b, n)?)
            }
            5 => {
                take(&mut b, 4)?;
                Field::Fixed32
            }
            _ => return None,
        };
        out.push((tag >> 3, value));
    }
    Some(out)
}

pub fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

pub fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let bits = (0..3).fold(0, |n, i| {
            n << 8 | usize::from(chunk.get(i).copied().unwrap_or(0))
        });
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(DIGITS[bits >> (18 - 6 * i) & 63])
            } else {
                '='
            });
        }
    }
    out
}

pub fn push_u32s(value: &Field, out: &mut Vec<u32>) -> Option<()> {
    match value {
        Field::Int(v) => out.push(*v as u32),
        Field::Bytes(mut b) => {
            while !b.is_empty() {
                out.push(varint(&mut b)? as u32);
            }
        }
        _ => return None,
    }
    Some(())
}

#[derive(Default)]
pub struct Message(pub Vec<u8>);

impl Message {
    fn raw(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push(v as u8 | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }
    pub fn int(mut self, field: u64, v: u64) -> Self {
        self.raw(field << 3);
        self.raw(v);
        self
    }
    pub fn fixed64(mut self, field: u64, v: u64) -> Self {
        self.raw(field << 3 | 1);
        self.0.extend(v.to_le_bytes());
        self
    }
    pub fn bytes(mut self, field: u64, v: &[u8]) -> Self {
        self.raw(field << 3 | 2);
        self.raw(v.len() as u64);
        self.0.extend(v);
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Js {
    Null,
    Bool(bool),
    Int(i32),
    Uint(u32),
    Num(f64),
    Str(String),
    Bytes(Vec<u8>),
    Function(u64),
    Array(Vec<Js>),
    Object(Vec<(String, Js)>),
}

impl Js {
    pub fn str(s: &str) -> Js {
        Js::Str(s.to_owned())
    }

    pub fn encode(&self) -> Vec<u8> {
        let m = Message::default();
        match self {
            Js::Null => m,
            Js::Bool(v) => m.int(1, u64::from(*v)),
            Js::Int(v) => m.int(2, i64::from(*v) as u64),
            Js::Uint(v) => m.int(3, u64::from(*v)),
            Js::Num(v) => m.fixed64(4, v.to_bits()),
            Js::Str(v) => m.bytes(5, v.as_bytes()),
            Js::Function(v) => m.int(6, *v),
            Js::Array(items) => items
                .iter()
                .fold(m.int(8, 1), |m, v| m.bytes(9, &v.encode())),
            Js::Object(props) => props.iter().fold(m.int(10, 1), |m, (k, v)| {
                m.bytes(
                    11,
                    &Message::default()
                        .bytes(1, k.as_bytes())
                        .bytes(2, &v.encode())
                        .0,
                )
            }),
            Js::Bytes(v) => m.bytes(12, v),
        }
        .0
    }

    pub fn decode(b: &[u8]) -> Option<Js> {
        Js::decode_nested(b, 0)
    }

    fn decode_nested(b: &[u8], depth: u32) -> Option<Js> {
        if depth > 32 {
            return None;
        }
        let (mut array, mut object) = (None, None);
        let mut out = Js::Null;
        for (n, v) in fields(b)? {
            match (n, v) {
                (1, Field::Int(v)) => out = Js::Bool(v != 0),
                (2, Field::Int(v)) => out = Js::Int(v as i32),
                (3, Field::Int(v)) => out = Js::Uint(v as u32),
                (4, Field::Fixed64(v)) => out = Js::Num(f64::from_bits(v)),
                (5, Field::Bytes(v)) => out = Js::Str(text(v)),
                (6, Field::Int(v)) => out = Js::Function(v),
                (12, Field::Bytes(v)) => out = Js::Bytes(v.to_vec()),
                (8, Field::Int(1)) => drop(array.get_or_insert_with(Vec::new)),
                (9, Field::Bytes(v)) => array
                    .get_or_insert_with(Vec::new)
                    .push(Js::decode_nested(v, depth + 1)?),
                (10, Field::Int(1)) => drop(object.get_or_insert_with(Vec::new)),
                (11, Field::Bytes(v)) => {
                    let (mut name, mut value) = (String::new(), Js::Null);
                    for (n, v) in fields(v)? {
                        match (n, v) {
                            (1, Field::Bytes(v)) => name = text(v),
                            (2, Field::Bytes(v)) => value = Js::decode_nested(v, depth + 1)?,
                            _ => {}
                        }
                    }
                    object.get_or_insert_with(Vec::new).push((name, value));
                }
                _ => {}
            }
        }
        Some(
            object
                .map(Js::Object)
                .or(array.map(Js::Array))
                .unwrap_or(out),
        )
    }

    pub fn as_str(&self) -> Option<&str> {
        if let Js::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Js::Int(v) => Some(i64::from(*v)),
            Js::Uint(v) => Some(i64::from(*v)),
            Js::Num(v) => Some(*v as i64),
            _ => None,
        }
    }
    pub fn items(&self) -> &[Js] {
        if let Js::Array(v) = self {
            v
        } else {
            &[]
        }
    }
    pub fn get(&self, name: &str) -> Option<&Js> {
        let Js::Object(props) = self else { return None };
        props.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub id: u32,
    pub browser: u32,
    pub body: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_values_round_trip() {
        let v = Js::Object(vec![
            (
                "a".into(),
                Js::Array(vec![
                    Js::Int(-1),
                    Js::Uint(u32::MAX),
                    Js::Bool(false),
                    Js::Null,
                ]),
            ),
            ("b".into(), Js::Num(1.5)),
            ("c".into(), Js::Function(u64::MAX)),
            ("d".into(), Js::Bytes(vec![0, 255])),
            ("e".into(), Js::Array(vec![])),
            ("f".into(), Js::str("ñ")),
        ]);
        assert_eq!(Js::decode(&v.encode()), Some(v));
    }

    #[test]
    fn malformed_input_is_rejected() {
        for bad in [&[0x0a, 5, 1][..], &[0x80], &[0x0f, 0], &[0x4a, 2, 0x4a, 9]] {
            assert_eq!(Js::decode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn base64_pads_short_input() {
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
        ] {
            assert_eq!(base64(input.as_bytes()), want);
        }
    }
}
