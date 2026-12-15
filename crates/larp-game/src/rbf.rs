//! The title's binary XML ("RBF0"): its menu layouts, prefabs and flow
//! graphs. A file is read into a tree, edited and written back. A file that
//! is read and written unchanged gives the same bytes.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Bool(bool),
    Float(f64),
    Str(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Elem(Elem),
    /// An element whose only content is one value, stored as a single token.
    Leaf(String, Value),
    /// Text of the element it is in. The title's strings end with a NUL.
    Text(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Elem {
    pub name: String,
    pub attrs: Vec<(String, Value)>,
    pub nodes: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    /// The header's version word. 1 means 8-byte numbers, anything else 4-byte.
    pub version: Option<u16>,
    pub root: Elem,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub &'static str, pub usize);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at byte {}", self.0, self.1)
    }
}

const VERSION: u16 = 0xFFFB;
const COMMENT: u16 = 0xFFFC;
const TEXT: u16 = 0xFFFD;
const LONG: u16 = 0xFFFE;
const END: u16 = 0xFFFF;
/// The title's deepest file has 37 levels.
const MAX_DEPTH: usize = 256;

impl Elem {
    pub fn new(name: &str) -> Self {
        Self { name: name.to_owned(), ..Self::default() }
    }

    /// `<name type="ty">`, the form of every polymorphic object.
    pub fn typed(name: &str, ty: &str) -> Self {
        let mut e = Self::new(name);
        e.attrs.push(("type".to_owned(), Value::Str(ty.as_bytes().to_vec())));
        e
    }

    /// `<name>text</name>`.
    pub fn text(name: &str, text: &str) -> Self {
        let mut e = Self::new(name);
        e.set_string(text);
        e
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == name).and_then(|(_, v)| match v {
            Value::Str(s) => std::str::from_utf8(s).ok(),
            _ => None,
        })
    }

    pub fn set_attr(&mut self, name: &str, value: &str) {
        let value = Value::Str(value.as_bytes().to_vec());
        match self.attrs.iter_mut().find(|(n, _)| n == name) {
            Some(attr) => attr.1 = value,
            None => self.attrs.push((name.to_owned(), value)),
        }
    }

    /// The element's text without its NUL.
    pub fn string(&self) -> Option<&str> {
        self.nodes.iter().find_map(|n| match n {
            Node::Text(t) => std::str::from_utf8(t.strip_suffix(&[0]).unwrap_or(t)).ok(),
            _ => None,
        })
    }

    pub fn set_string(&mut self, text: &str) {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        self.nodes = vec![Node::Text(bytes)];
    }

    pub fn elems(&self) -> impl Iterator<Item = &Elem> {
        self.nodes.iter().filter_map(|n| match n {
            Node::Elem(e) => Some(e),
            _ => None,
        })
    }

    pub fn elems_mut(&mut self) -> impl Iterator<Item = &mut Elem> {
        self.nodes.iter_mut().filter_map(|n| match n {
            Node::Elem(e) => Some(e),
            _ => None,
        })
    }

    pub fn get(&self, name: &str) -> Option<&Elem> {
        self.elems().find(|e| e.name == name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Elem> {
        self.elems_mut().find(|e| e.name == name)
    }

    /// The child element `name`, added when it is missing.
    pub fn entry(&mut self, name: &str) -> &mut Elem {
        let at = match self.nodes.iter().position(|n| matches!(n, Node::Elem(e) if e.name == name)) {
            Some(at) => at,
            None => {
                self.nodes.push(Node::Elem(Elem::new(name)));
                self.nodes.len() - 1
            }
        };
        match &mut self.nodes[at] {
            Node::Elem(e) => e,
            _ => unreachable!("the node at this index is an element"),
        }
    }

    /// The text of the child element `name`.
    pub fn string_of(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(Elem::string)
    }

    pub fn push(&mut self, child: Elem) -> &mut Self {
        self.nodes.push(Node::Elem(child));
        self
    }

    pub fn with(mut self, child: Elem) -> Self {
        self.push(child);
        self
    }

    pub fn with_leaf(mut self, name: &str, value: Value) -> Self {
        self.set_leaf(name, value);
        self
    }

    /// Removes every child named `name`, element or value.
    pub fn remove(&mut self, name: &str) {
        self.nodes.retain(|n| match n {
            Node::Elem(e) => e.name != name,
            Node::Leaf(n, _) => n != name,
            Node::Text(_) => true,
        });
    }

    /// Sets the child `name` to `text`, replacing an element or value of that name.
    pub fn set(&mut self, name: &str, text: &str) {
        self.remove(name);
        self.push(Elem::text(name, text));
    }

    /// Sets the child `name` to a number or a flag, replacing what has that name.
    pub fn set_leaf(&mut self, name: &str, value: Value) {
        self.remove(name);
        self.nodes.push(Node::Leaf(name.to_owned(), value));
    }
}

impl Doc {
    pub fn parse(data: &[u8]) -> Result<Self, Error> {
        if !data.starts_with(b"RBF0") {
            return Err(Error("not an RBF0 file", 0));
        }
        let mut r = Reader { data, at: 4, names: Vec::new(), wide: false };
        let mut version = None;
        let mut first = r.u16()?;
        if first == VERSION {
            let word = r.u16()?;
            version = Some(word);
            r.wide = word == 1;
            first = r.u16()?;
        }
        let (ty, name) = r.named(first)?;
        if ty != 0 {
            return Err(Error("the root is not an element", r.at));
        }
        let root = r.elem(name, 0)?;
        if r.at != data.len() {
            return Err(Error("bytes after the root element", r.at));
        }
        Ok(Self { version, root })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut w = Writer { out: b"RBF0".to_vec(), names: HashMap::new(), wide: self.version == Some(1) };
        if let Some(version) = self.version {
            w.u16(VERSION);
            w.u16(version);
        }
        w.elem(&self.root);
        w.out
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    names: Vec<String>,
    wide: bool,
}

impl Reader<'_> {
    fn bytes(&mut self, len: usize) -> Result<&[u8], Error> {
        let end = self.at.checked_add(len).filter(|&end| end <= self.data.len());
        let end = end.ok_or(Error("the file ends early", self.at))?;
        let bytes = &self.data[self.at..end];
        self.at = end;
        Ok(bytes)
    }

    fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_le_bytes(self.bytes(2)?.try_into().expect("two bytes")))
    }

    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().expect("four bytes")))
    }

    /// The type and name of the token whose first word is `word`.
    fn named(&mut self, word: u16) -> Result<(u8, String), Error> {
        let (ty, id) = if word == LONG {
            let long = self.u32()?;
            ((long >> 28) as u8, (long & 0x0FFF_FFFF) as usize)
        } else {
            ((word >> 12) as u8, usize::from(word & 0xFFF))
        };
        if id == self.names.len() {
            let len = usize::from(self.u16()?);
            let name = String::from_utf8(self.bytes(len)?.to_vec()).map_err(|_| Error("a name is not UTF-8", self.at))?;
            self.names.push(name);
        }
        let name = self.names.get(id).ok_or(Error("a name is used before it is defined", self.at))?;
        Ok((ty, name.clone()))
    }

    fn value(&mut self, ty: u8) -> Result<Value, Error> {
        Ok(match ty {
            1 if self.wide => Value::Int(i64::from_le_bytes(self.bytes(8)?.try_into().expect("eight bytes"))),
            1 => Value::Int(i64::from(self.u32()? as i32)),
            2 => Value::Bool(true),
            3 => Value::Bool(false),
            4 if self.wide => Value::Float(f64::from_le_bytes(self.bytes(8)?.try_into().expect("eight bytes"))),
            4 => Value::Float(f64::from(f32::from_bits(self.u32()?))),
            6 => {
                let len = usize::from(self.u16()?);
                Value::Str(self.bytes(len)?.to_vec())
            }
            _ => return Err(Error("unknown value type", self.at)),
        })
    }

    fn elem(&mut self, name: String, depth: usize) -> Result<Elem, Error> {
        if depth > MAX_DEPTH {
            return Err(Error("elements are nested too deep", self.at));
        }
        if self.u16()? != 0 || self.u16()? != 0 {
            return Err(Error("an element's unused words are not zero", self.at));
        }
        let mut elem = Elem { name, ..Elem::default() };
        for _ in 0..self.u16()? {
            let word = self.u16()?;
            let (ty, name) = self.named(word)?;
            elem.attrs.push((name, self.value(ty)?));
        }
        loop {
            let word = self.u16()?;
            match word {
                END => return Ok(elem),
                TEXT => {
                    let len = self.u32()? as usize;
                    elem.nodes.push(Node::Text(self.bytes(len)?.to_vec()));
                }
                VERSION | COMMENT => return Err(Error("a header or comment token inside an element", self.at)),
                _ => {
                    let (ty, name) = self.named(word)?;
                    elem.nodes.push(match ty {
                        0 => Node::Elem(self.elem(name, depth + 1)?),
                        1..=4 => Node::Leaf(name, self.value(ty)?),
                        _ => return Err(Error("unknown node type", self.at)),
                    });
                }
            }
        }
    }
}

struct Writer {
    out: Vec<u8>,
    names: HashMap<String, u32>,
    wide: bool,
}

impl Writer {
    fn u16(&mut self, v: u16) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    fn named(&mut self, ty: u8, name: &str) {
        let next = self.names.len() as u32;
        let id = *self.names.entry(name.to_owned()).or_insert(next);
        // The title's own writer uses the short form up to 0x1FFF, which its
        // reader takes for another type. The long form reads back right.
        if id < 0x1000 {
            self.u16((u16::from(ty) << 12) | id as u16);
        } else {
            self.u16(LONG);
            self.out.extend_from_slice(&((u32::from(ty) << 28) | id).to_le_bytes());
        }
        if id == next {
            self.u16(name.len() as u16);
            self.out.extend_from_slice(name.as_bytes());
        }
    }

    fn value(&mut self, name: &str, value: &Value) {
        match value {
            Value::Int(v) => {
                self.named(1, name);
                if self.wide {
                    self.out.extend_from_slice(&v.to_le_bytes());
                } else {
                    self.out.extend_from_slice(&(*v as i32).to_le_bytes());
                }
            }
            Value::Bool(v) => self.named(if *v { 2 } else { 3 }, name),
            Value::Float(v) => {
                self.named(4, name);
                if self.wide {
                    self.out.extend_from_slice(&v.to_le_bytes());
                } else {
                    self.out.extend_from_slice(&(*v as f32).to_bits().to_le_bytes());
                }
            }
            Value::Str(v) => {
                self.named(6, name);
                self.u16(v.len() as u16);
                self.out.extend_from_slice(v);
            }
        }
    }

    fn elem(&mut self, elem: &Elem) {
        self.named(0, &elem.name);
        self.u16(0);
        self.u16(0);
        self.u16(elem.attrs.len() as u16);
        for (name, value) in &elem.attrs {
            self.value(name, value);
        }
        for node in &elem.nodes {
            match node {
                Node::Elem(child) => self.elem(child),
                Node::Leaf(name, value) => self.value(name, value),
                Node::Text(text) => {
                    self.u16(TEXT);
                    self.out.extend_from_slice(&(text.len() as u32).to_le_bytes());
                    self.out.extend_from_slice(text);
                }
            }
        }
        self.u16(END);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// The title's own files are not in this repository. Tests that need them
    /// are ignored, and read `LARP_RBF_SAMPLES` (a folder of extracted `.zmt`
    /// files) when they are asked for with `--ignored`.
    pub(crate) fn samples() -> PathBuf {
        std::env::var_os("LARP_RBF_SAMPLES").map(PathBuf::from).expect("LARP_RBF_SAMPLES names the folder of the title's layout files")
    }

    fn files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("a readable samples folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                files(&path, out);
            } else {
                out.push(path);
            }
        }
    }

    #[test]
    fn a_built_tree_reads_back_the_same() {
        let root = Elem::typed("Item", "rage__fwuiGrid")
            .with(Elem::text("Name", "ROW"))
            .with_leaf("Visible", Value::Bool(false))
            .with_leaf("column", Value::Int(-2))
            .with_leaf("width", Value::Float(64.0))
            .with(Elem::new("Children").with(Elem::text("Name", "ROW")));
        for version in [Some(1), None] {
            let doc = Doc { version, root: root.clone() };
            assert_eq!(Doc::parse(&doc.write()), Ok(doc));
        }
    }

    #[test]
    fn a_damaged_file_is_an_error() {
        let bytes = Doc { version: Some(1), root: Elem::text("Name", "ROW") }.write();
        assert!(Doc::parse(&bytes[..bytes.len() - 1]).is_err());
        assert!(Doc::parse(b"RBF1").is_err());
    }

    #[test]
    #[ignore = "requires the title's layout files in LARP_RBF_SAMPLES"]
    fn every_stock_file_is_written_back_byte_for_byte() {
        let dir = samples();
        let mut paths = Vec::new();
        files(&dir, &mut paths);
        let mut checked = 0;
        for path in paths {
            let bytes = std::fs::read(&path).expect("a readable sample");
            if !bytes.starts_with(b"RBF0") {
                continue;
            }
            let doc = Doc::parse(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(doc.write() == bytes, "{} changed", path.display());
            checked += 1;
        }
        assert!(checked > 1000, "only {checked} files in LARP_RBF_SAMPLES");
    }
}
