//! What a mod says about itself in `fabric.mod.json`. Jars come from anywhere, so nothing in them is trusted.
use crate::problem::{Problem, Result};
use serde_json::{Map, Value};
use std::fs::File;
use std::io::{Cursor, Read, Seek};
use std::path::Path;
use zip::ZipArchive;

const ABOUT: &str = "fabric.mod.json";
const MOST_JSON: u64 = 1 << 20;
const MOST_ICON: u64 = 2 << 20;
const MOST_NESTED: u64 = 64 << 20;
/// All nested jars of one mod with their metadata together, and everything in a jar unpacked.
const MOST_READ: u64 = 256 << 20;
const MOST_UNPACKED: u64 = 1 << 30;
const MOST_ENTRIES: usize = 100_000;
const DEEPEST: u32 = 4;

/// A mod ID and the versions of it that are meant; none is any.
pub type Range = (String, Vec<String>);

#[derive(Clone, Debug, Default)]
pub struct About {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: Vec<String>,
    icon: Option<String>,
    pub client: bool,
    /// Every ID with its version that this jar brings, those of nested jars too.
    pub provides: Vec<(String, String)>,
    pub depends: Vec<Range>,
    pub breaks: Vec<Range>,
}

impl About {
    pub fn has_icon(&self) -> bool {
        self.icon.is_some()
    }
}

type Zip<R> = ZipArchive<R>;

fn open<R: Read + Seek>(reader: R) -> Result<Zip<R>> {
    let zip = ZipArchive::new(reader).map_err(|_| Problem::bad("This file is not a jar, or it is damaged."))?;
    if zip.len() > MOST_ENTRIES || zip.decompressed_size().is_some_and(|size| size > u128::from(MOST_UNPACKED)) {
        return Err(Problem::bad("This jar would unpack to far more than a mod needs."));
    }
    Ok(zip)
}

/// Reads one file, however large the jar claims it is. None if it is missing or too large.
fn read<R: Read + Seek>(zip: &mut Zip<R>, name: &str, most: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    zip.by_name(name).ok()?.take(most + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= most).then_some(bytes)
}

/// Many mods have JSON that is slightly wrong but that Fabric accepts: line breaks in texts, comments, a comma too many.
fn tolerant(bytes: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    if let Ok(value) = serde_json::from_str(text) {
        return Some(value);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                out.push(c);
            }
            '\\' if quoted => {
                out.push(c);
                out.extend(chars.next());
            }
            c if quoted && c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            '/' if !quoted && chars.peek() == Some(&'/') => while chars.next_if(|c| *c != '\n').is_some() {},
            '/' if !quoted && chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            ']' | '}' if !quoted => {
                let end = out.trim_end();
                out.truncate(end.strip_suffix(',').unwrap_or(end).len());
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    serde_json::from_str(&out).ok()
}

fn text(about: &Map<String, Value>, key: &str) -> String {
    about.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_owned()
}

fn ranges(about: &Map<String, Value>, key: &str) -> Vec<Range> {
    let Some(Value::Object(wanted)) = about.get(key) else { return vec![] };
    let versions = |v: &Value| match v {
        Value::String(one) => vec![one.clone()],
        Value::Array(any) => any.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => vec![],
    };
    wanted.iter().map(|(id, v)| (id.clone(), versions(v))).collect()
}

fn icon(about: &Map<String, Value>) -> Option<String> {
    let path = match about.get("icon")? {
        Value::String(path) => path,
        // By size; the largest up to 128 pixels is enough for a list.
        Value::Object(sizes) => {
            let size = |key: &str| key.split('x').next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
            let best = sizes.iter().max_by_key(|(key, _)| if size(key) <= 128 { size(key) as i64 } else { -i64::from(size(key)) })?;
            best.1.as_str()?
        }
        _ => return None,
    };
    Some(path.trim_start_matches("./").trim_start_matches('/').to_owned())
}

fn about<R: Read + Seek>(zip: &mut Zip<R>, depth: u32, budget: &mut u64) -> Result<About> {
    let json = read(zip, ABOUT, MOST_JSON.min(*budget)).ok_or_else(|| {
        let other = [("META-INF/neoforge.mods.toml", "NeoForge"), ("META-INF/mods.toml", "Forge"), ("quilt.mod.json", "Quilt"), ("plugin.yml", "Bukkit servers"), ("pack.mcmeta", "resource or data packs")];
        match other.iter().find(|(file, _)| zip.index_for_name(file).is_some()) {
            Some((_, loader)) => Problem::bad(format!("This jar is made for {loader}, not for Fabric.")),
            None => Problem::bad("This jar is not a Fabric mod: it has no fabric.mod.json."),
        }
    })?;
    *budget -= json.len() as u64;
    let value = tolerant(&json).ok_or_else(|| Problem::bad("This mod's fabric.mod.json cannot be read."))?;
    // Very old mods have a list with one entry.
    let value = if let Value::Array(mut list) = value { if list.is_empty() { Value::Null } else { list.swap_remove(0) } } else { value };
    let Value::Object(json) = value else { return Err(Problem::bad("This mod's fabric.mod.json cannot be read.")) };

    let (id, version) = (text(&json, "id"), text(&json, "version"));
    if id.is_empty() {
        return Err(Problem::bad("This mod's fabric.mod.json does not say which mod it is."));
    }
    let authors = json.get("authors").and_then(Value::as_array).into_iter().flatten();
    let authors = authors.filter_map(|a| a.as_str().or_else(|| a["name"].as_str()).map(str::to_owned)).collect();
    let mut provides = vec![(id.clone(), version.clone())];
    provides.extend(json.get("provides").and_then(Value::as_array).into_iter().flatten().filter_map(|p| Some((p.as_str()?.to_owned(), version.clone()))));

    let nested = json.get("jars").and_then(Value::as_array).into_iter().flatten().filter_map(|j| j["file"].as_str());
    for file in nested.take_while(|_| depth < DEEPEST) {
        let Some(bytes) = read(zip, file, MOST_NESTED.min(*budget)) else { continue };
        *budget -= bytes.len() as u64;
        // A nested jar that cannot be read is Fabric's to complain about.
        if let Ok(inner) = open(Cursor::new(bytes)).and_then(|mut inner| about(&mut inner, depth + 1, budget)) {
            provides.extend(inner.provides);
        }
    }
    let name = text(&json, "name");
    Ok(About {
        name: if name.is_empty() { id.clone() } else { name },
        id,
        version,
        description: text(&json, "description"),
        authors,
        icon: icon(&json),
        client: json.get("environment").and_then(Value::as_str) != Some("server"),
        provides,
        depends: ranges(&json, "depends"),
        breaks: ranges(&json, "breaks"),
    })
}

pub fn inspect(path: &Path) -> Result<About> {
    about(&mut open(File::open(path)?)?, 0, &mut MOST_READ.clone())
}

pub fn read_icon(path: &Path, about: &About) -> Option<Vec<u8>> {
    read(&mut open(File::open(path).ok()?).ok()?, about.icon.as_ref()?, MOST_ICON)
}

/// The place in the list of the first class that a jar has. Classes are written as `some.package.Name`.
pub fn first_class(path: &Path, classes: &[String]) -> Option<usize> {
    let zip = open(File::open(path).ok()?).ok()?;
    classes.iter().position(|class| zip.index_for_name(&format!("{}.class", class.replace('.', "/"))).is_some())
}

/// What kind of picture this is, by its first bytes. SVG is left out as it can hold scripts.
pub fn picture_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testing::Folder;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    pub fn jar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn look(bytes: &[u8]) -> Result<About> {
        let folder = Folder::new();
        let path = folder.0.join("x.jar");
        std::fs::write(&path, bytes).unwrap();
        inspect(&path)
    }

    #[test]
    fn reads_odd_json_and_nested_jars() {
        let inner = jar(&[(ABOUT, br#"{"id":"inner","version":"2.0","provides":["alias"]}"#)]);
        let json = "\u{feff}{ // comment\n\"id\": \"outer\", \"version\": \"1.0\", \"description\": \"two\nlines /* kept */\", /* x */\n\"authors\": [\"A\", {\"name\": \"B\"}, 3],\
            \"icon\": {\"16x16\": \"s.png\", \"128x128\": \"./m.png\", \"512x512\": \"l.png\"}, \"depends\": {\"a\": \"*\", \"b\": [\"1\", \"2\"]}, \"jars\": [{\"file\": \"META-INF/jars/i.jar\"}, {\"file\": \"gone.jar\"}],}";
        let about = look(&jar(&[(ABOUT, json.as_bytes()), ("META-INF/jars/i.jar", &inner)])).unwrap();
        assert_eq!((about.id.as_str(), about.name.as_str(), about.description.as_str()), ("outer", "outer", "two\nlines /* kept */"));
        assert_eq!(about.authors, ["A", "B"]);
        assert_eq!(about.icon.as_deref(), Some("m.png"));
        assert_eq!(about.provides, [("outer", "1.0"), ("inner", "2.0"), ("alias", "2.0")].map(|(a, b)| (a.to_owned(), b.to_owned())));
        assert_eq!(about.depends[1], ("b".to_owned(), vec!["1".to_owned(), "2".to_owned()]));
    }

    #[test]
    fn refuses_what_is_not_a_mod() {
        assert!(look(b"hello").unwrap_err().text.contains("not a jar"));
        assert!(look(&jar(&[("a.txt", b"")])).unwrap_err().text.contains("not a Fabric mod"));
        assert!(look(&jar(&[("META-INF/neoforge.mods.toml", b"")])).unwrap_err().text.contains("NeoForge"));
        assert!(look(&jar(&[(ABOUT, b"{\"id\":")])).is_err());
        let bomb = vec![b' '; MOST_JSON as usize + 10];
        assert!(look(&jar(&[(ABOUT, &bomb)])).is_err(), "metadata that unpacks to too much");
    }

    #[test]
    fn nested_metadata_counts_too() {
        let mut json = br#"{"id":"i","version":"1"}"#.to_vec();
        json.resize(MOST_JSON as usize, b' ');
        let inner = jar(&[(ABOUT, &json)]);
        let list = vec![r#"{"file":"i.jar"}"#; 1000].join(",");
        let about = look(&jar(&[(ABOUT, format!(r#"{{"id":"o","version":"1","jars":[{list}]}}"#).as_bytes()), ("i.jar", &inner)])).unwrap();
        assert!(about.provides.len() <= 257, "{} MB were unpacked", about.provides.len());
    }
}
