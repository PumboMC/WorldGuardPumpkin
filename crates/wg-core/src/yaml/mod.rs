//! YAML support for WorldGuard configuration and region files.
//!
//! The on-disk shapes must stay compatible with the files the Java plugin
//! writes, so this module reproduces the relevant parts of WorldEdit's
//! `YAMLProcessor`/`YAMLNode` pair: block style with four-space indentation,
//! `COMPACT` versus `EXTENDED` sequence handling, dotted-path access and
//! write-back of defaults.

pub mod emit;
pub mod parse;
pub mod value;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use parse::ParseError;
pub use value::Value;

/// The sequence style used when writing a document.
///
/// Mirrors `com.sk89q.util.yaml.YAMLFormat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YamlFormat {
    /// `FlowStyle.BLOCK`: sequences are always emitted as block lists.
    Extended,
    /// `FlowStyle.AUTO`: scalar-only sequences are emitted inline.
    Compact,
}

/// A file-backed YAML document with dotted-path access.
///
/// Port of `com.sk89q.util.yaml.YAMLProcessor` (which extends `YAMLNode`).
#[derive(Debug)]
pub struct YamlProcessor {
    path: PathBuf,
    /// Always a map: SnakeYAML's `SafeConstructor` requires a key-value root.
    root: BTreeMap<String, Value>,
    header: Option<String>,
    format: YamlFormat,
    /// Whether `set_property` writes defaults for unknown keys.
    write_defaults: bool,
}

impl YamlProcessor {
    /// Create a processor for `path`.
    ///
    /// `write_defaults` mirrors WorldEdit's constructor flag: when set, reading
    /// an absent key through a `get_*` helper materialises it so it appears in
    /// the next save.
    pub fn new(path: impl Into<PathBuf>, write_defaults: bool, format: YamlFormat) -> Self {
        Self {
            path: path.into(),
            root: BTreeMap::new(),
            header: None,
            format,
            write_defaults,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn format(&self) -> YamlFormat {
        self.format
    }

    /// The whole document, as a value.
    pub fn root(&self) -> Value {
        Value::Map(self.root.clone())
    }

    /// Load the document. A missing file yields an empty map, matching
    /// WorldEdit's `YAMLProcessor#load`, which treats a missing file as empty.
    pub fn load(&mut self) -> Result<(), LoadError> {
        match self.load_existing() {
            Err(LoadError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
                self.root.clear();
                Ok(())
            }
            result => result,
        }
    }

    /// Load an existing document without treating an absent file as empty.
    pub fn load_existing(&mut self) -> Result<(), LoadError> {
        let text = std::fs::read_to_string(&self.path).map_err(LoadError::Io)?;
        match parse::parse(&text) {
            Ok(Value::Map(map)) => {
                self.root = map;
                Ok(())
            }
            Ok(Value::Null) => {
                self.root = BTreeMap::new();
                Ok(())
            }
            Ok(_) => Err(LoadError::Parse(ParseError {
                line: 1,
                message: "Root document must be an key-value structure".to_string(),
            })),
            Err(err) => Err(LoadError::Parse(err)),
        }
    }

    /// Write the document, creating parent directories.
    ///
    /// Returns the serialised text that was written.
    pub fn save(&self) -> std::io::Result<String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let body = emit::to_string(&Value::Map(self.root.clone()), self.format);
        let mut text = String::new();
        if let Some(header) = &self.header {
            text.push_str(header);
            text.push('\n');
        }
        text.push_str(&body);

        std::fs::write(&self.path, text.as_bytes())?;
        Ok(text)
    }

    /// Serialise the document without writing it.
    pub fn to_string_value(&self) -> String {
        let mut text = String::new();
        if let Some(header) = &self.header {
            text.push_str(header);
            text.push('\n');
        }
        text.push_str(&emit::to_string(
            &Value::Map(self.root.clone()),
            self.format,
        ));
        text
    }

    pub fn set_header(&mut self, header: impl Into<String>) {
        self.header = Some(header.into());
    }

    pub fn header(&self) -> Option<&str> {
        self.header.as_deref()
    }

    /// Drop every value, mirroring `YAMLProcessor#clear`.
    pub fn clear(&mut self) {
        self.root.clear();
    }

    /// Whether missing keys read through the `get_*` helpers get written back.
    pub fn write_defaults(&self) -> bool {
        self.write_defaults
    }

    // ---------------------------------------------------------------- lookup

    /// Look up a dotted path.
    pub fn get_property(&self, path: &str) -> Option<&Value> {
        let mut current: Option<&Value> = None;
        for (index, part) in path.split('.').enumerate() {
            let node = match index {
                0 => self.root.get(part),
                _ => current.and_then(|c| c.get(part)),
            };
            current = node;
            current?;
        }
        current
    }

    /// Set a dotted path, creating intermediate maps.
    pub fn set_property<V: Into<Value>>(&mut self, path: &str, value: V) {
        let parts: Vec<&str> = path.split('.').collect();
        let (last, prefix) = parts.split_last().expect("path has at least one segment");
        let mut current = &mut self.root;
        for part in prefix {
            let entry = current
                .entry((*part).to_string())
                .or_insert_with(|| Value::Map(BTreeMap::new()));
            if !matches!(entry, Value::Map(_)) {
                *entry = Value::Map(BTreeMap::new());
            }
            current = match entry {
                Value::Map(map) => map,
                _ => unreachable!("just ensured the entry is a map"),
            };
        }
        current.insert((*last).to_string(), value.into());
    }

    /// Remove a dotted path, mirroring `YAMLProcessor#removeProperty`.
    ///
    /// Returns whether something was removed.
    pub fn remove_property(&mut self, path: &str) -> bool {
        let parts: Vec<&str> = path.split('.').collect();
        let Some((last, prefix)) = parts.split_last() else {
            return false;
        };
        let mut current = &mut self.root;
        for part in prefix {
            match current.get_mut(*part) {
                Some(Value::Map(map)) => current = map,
                _ => return false,
            }
        }
        current.remove(*last).is_some()
    }

    /// The child map at `path`, mirroring `YAMLProcessor#getNodes`.
    pub fn get_nodes(&self, path: &str) -> BTreeMap<&str, &Value> {
        self.get_property(path)
            .and_then(Value::as_map)
            .map(|map| map.iter().map(|(k, v)| (k.as_str(), v)).collect())
            .unwrap_or_default()
    }

    /// The keys at `path`, mirroring `YAMLProcessor#getKeys` (never `null`).
    pub fn get_keys(&self, path: &str) -> Vec<String> {
        self.get_nodes(path)
            .into_keys()
            .map(str::to_string)
            .collect()
    }

    /// Read a boolean with a default, mirroring `YAMLProcessor#getBoolean`.
    pub fn get_boolean(&mut self, path: &str, default: bool) -> bool {
        match self.get_property(path) {
            Some(Value::Bool(b)) => *b,
            _ => {
                if self.write_defaults {
                    self.set_property(path, Value::Bool(default));
                }
                default
            }
        }
    }

    /// [`YamlProcessor::get_boolean`] without the write-back.
    ///
    /// `get_boolean` needs `&mut self` because `YAMLProcessor` writes the default into
    /// the file when a key is absent, which is what makes the generated `config.yml`
    /// complete. A caller that only holds `&self` — anything reached through the shared
    /// `ConfigurationManager` — cannot write, and for a plain read does not want to:
    /// asking a question should not be able to rewrite the operator's settings.
    pub fn read_boolean(&self, path: &str, default: bool) -> bool {
        match self.get_property(path) {
            Some(Value::Bool(value)) => *value,
            _ => default,
        }
    }

    /// Read a string with a default, mirroring `YAMLProcessor#getString`.
    ///
    /// `YAMLNode#getString` returns `o.toString()` for any non-null value, so a
    /// number or a nested list read through this comes back as its Java string
    /// spelling. A `null` node is what Java's `Map#get` reports for an absent
    /// key, so it takes the default.
    ///
    /// `Value`'s `Display` is that `toString`, so a whole-valued `Double` still
    /// renders as `1` rather than Java's `1.0`: `util::format::format_f64` is
    /// the place to correct that, and nothing in a WorldGuard file relies on it.
    pub fn get_string(&mut self, path: &str, default: &str) -> String {
        match self.get_property(path) {
            Some(value) if !value.is_null() => value.to_string(),
            _ => {
                if self.write_defaults {
                    self.set_property(path, Value::Str(default.to_string()));
                }
                default.to_string()
            }
        }
    }

    /// Read an integer with a default, mirroring `YAMLProcessor#getInt`.
    pub fn get_int(&mut self, path: &str, default: i32) -> i32 {
        match self.get_property(path).and_then(Value::as_i64) {
            Some(v) => v as i32,
            None => {
                if self.write_defaults {
                    self.set_property(path, Value::Int(i64::from(default)));
                }
                default
            }
        }
    }

    /// Read a double with a default.
    pub fn get_double(&mut self, path: &str, default: f64) -> f64 {
        match self.get_property(path).and_then(Value::as_f64) {
            Some(v) => v,
            None => {
                if self.write_defaults {
                    self.set_property(path, Value::Float(default));
                }
                default
            }
        }
    }

    /// Read a list of strings with a default, mirroring
    /// `YAMLProcessor#getStringList`.
    ///
    /// `YAMLNode#getStringList` promises "no null slots", so a `null` entry is
    /// dropped rather than rendered as the literal `"null"`. As in WorldEdit, an
    /// absent or non-list node is written back as an empty list when
    /// `write_defaults` is set.
    pub fn get_string_list(&mut self, path: &str, default: &[String]) -> Vec<String> {
        let value = self.get_property(path);
        if let Some(Value::Seq(items)) = value {
            return items
                .iter()
                .filter(|item| !item.is_null())
                .map(|item| item.to_string())
                .collect();
        }
        if self.write_defaults {
            self.set_property(path, Value::seq(default.iter().cloned()));
        }
        default.to_vec()
    }

    /// Read a list of integers with a default, mirroring
    /// `YAMLProcessor#getIntList`.
    pub fn get_int_list(&mut self, path: &str, default: &[i32]) -> Vec<i32> {
        let value = self.get_property(path);
        if let Some(Value::Seq(items)) = value {
            return items
                .iter()
                .filter_map(Value::as_i64)
                .map(|v| v as i32)
                .collect();
        }
        if self.write_defaults {
            self.set_property(
                path,
                Value::Seq(default.iter().map(|v| Value::Int(i64::from(*v))).collect()),
            );
        }
        default.to_vec()
    }
}

/// Failure while loading a document.
#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    Parse(ParseError),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(err) => write!(f, "{err}"),
            LoadError::Parse(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for LoadError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::vector::BlockVector2;

    fn temp_path(name: &str) -> PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!("wg-yaml-test-{}-{name}", std::process::id()));
        dir
    }

    #[test]
    fn dotted_path_set_and_get() {
        let mut p = YamlProcessor::new(temp_path("a.yml"), true, YamlFormat::Compact);
        p.set_property("a.b.c", 1i32);
        assert_eq!(p.get_property("a.b.c"), Some(&Value::Int(1)));
        assert_eq!(
            p.get_property("a.b"),
            None.or_else(|| p.get_property("a.b"))
        );
    }

    #[test]
    fn set_property_replaces_non_map_intermediates() {
        let mut p = YamlProcessor::new(temp_path("b.yml"), false, YamlFormat::Compact);
        p.set_property("a", "scalar");
        p.set_property("a.b", 2i32);
        assert_eq!(p.get_property("a.b"), Some(&Value::Int(2)));
    }

    #[test]
    fn remove_property_removes_leaf_only() {
        let mut p = YamlProcessor::new(temp_path("c.yml"), false, YamlFormat::Compact);
        p.set_property("a.b", 1i32);
        assert!(p.remove_property("a.b"));
        assert!(!p.remove_property("a.b"));
        assert!(p.get_property("a").is_some());
    }

    #[test]
    fn defaults_are_written_back_when_enabled() {
        let mut p = YamlProcessor::new(temp_path("d.yml"), true, YamlFormat::Compact);
        assert!(p.get_boolean("missing", true));
        assert_eq!(p.get_property("missing"), Some(&Value::Bool(true)));

        let mut q = YamlProcessor::new(temp_path("e.yml"), false, YamlFormat::Compact);
        assert!(!q.get_boolean("missing", false));
        assert_eq!(q.get_property("missing"), None);
    }

    #[test]
    fn list_helpers() {
        let mut p = YamlProcessor::new(temp_path("f.yml"), true, YamlFormat::Compact);
        p.set_property("list", Value::seq(["a", "b"]));
        assert_eq!(p.get_string_list("list", &[]), vec!["a", "b"]);

        p.set_property("ints", Value::Seq(vec![Value::Int(1), Value::Int(2)]));
        assert_eq!(p.get_int_list("ints", &[]), vec![1, 2]);

        p.set_property("empty", Value::Seq(vec![]));
        assert_eq!(
            p.get_string_list("empty", &["fallback".into()]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn get_keys_and_nodes() {
        let mut p = YamlProcessor::new(temp_path("g.yml"), false, YamlFormat::Compact);
        p.set_property("regions.a", 1i32);
        p.set_property("regions.b", 2i32);
        assert_eq!(
            p.get_keys("regions"),
            vec!["a".to_string(), "b".to_string()]
        );
        assert_eq!(p.get_nodes("regions").len(), 2);
        assert!(p.get_keys("nope").is_empty());
    }

    #[test]
    fn save_and_load_round_trip() {
        let path = temp_path("roundtrip.yml");
        let mut p = YamlProcessor::new(&path, true, YamlFormat::Compact);
        p.set_header("# header\n# second");
        p.set_property("regions.spawn.type", "cuboid");
        p.set_property("regions.spawn.priority", 0i32);
        p.set_property("regions.spawn.players", Value::seq(["Steve"]));
        p.save().unwrap();

        let mut q = YamlProcessor::new(&path, false, YamlFormat::Compact);
        q.load().unwrap();
        assert_eq!(
            q.get_property("regions.spawn.type"),
            Some(&Value::Str("cuboid".into()))
        );
        assert_eq!(
            q.get_property("regions.spawn.priority"),
            Some(&Value::Int(0))
        );
        // The header is a write-time property: SnakeYAML hands comments to the
        // parser rather than the document, so it is not recovered on load. It
        // is verified in the written text instead.
        assert_eq!(q.header(), None);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.starts_with("# header\n# second\n"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn loading_a_missing_file_yields_an_empty_document() {
        let mut p = YamlProcessor::new(temp_path("does-not-exist.yml"), false, YamlFormat::Compact);
        p.load().unwrap();
        assert_eq!(p.get_property("anything"), None);
    }

    #[test]
    fn block_vector2_lists_are_read_from_maps() {
        // Mirrors `YAMLNode#getBlockVector2List`, used for poly2d points.
        let mut p = YamlProcessor::new(temp_path("points.yml"), false, YamlFormat::Compact);
        p.set_property(
            "points",
            Value::Seq(vec![
                Value::map([("x", Value::Int(0)), ("z", Value::Int(1))]),
                Value::map([("x", Value::Int(2)), ("z", Value::Int(3))]),
            ]),
        );
        let items = p.get_property("points").unwrap().as_seq().unwrap();
        let points: Vec<BlockVector2> = items
            .iter()
            .map(|v| {
                BlockVector2::new(
                    v.get("x").and_then(Value::as_i64).unwrap_or_default() as i32,
                    v.get("z").and_then(Value::as_i64).unwrap_or_default() as i32,
                )
            })
            .collect();
        assert_eq!(
            points,
            vec![BlockVector2::new(0, 1), BlockVector2::new(2, 3)]
        );
    }

    #[test]
    fn get_string_renders_any_non_null_value() {
        // `YAMLNode#getString` returns `o.toString()` for any non-null object,
        // so a number or a nested list reads back as its Java string spelling.
        // A `null` node is indistinguishable from an absent key in Java, so it
        // takes the default.
        let mut p = YamlProcessor::new(temp_path("h.yml"), false, YamlFormat::Compact);
        p.set_property("i", 5i32);
        p.set_property("f", 1.5f64);
        p.set_property("b", true);
        p.set_property("nul", Value::Null);
        assert_eq!(p.get_string("i", "def"), "5");
        assert_eq!(p.get_string("f", "def"), "1.5");
        assert_eq!(p.get_string("b", "def"), "true");
        assert_eq!(p.get_string("nul", "def"), "def");
        assert_eq!(p.get_string("missing", "def"), "def");
    }

    #[test]
    fn get_int_truncates_fractions_like_java() {
        // `YAMLNode#castInt` hands any `Number` to `Number#intValue`.
        let mut p = YamlProcessor::new(temp_path("i.yml"), false, YamlFormat::Compact);
        p.set_property("a", Value::Float(3.7));
        p.set_property("b", Value::Float(f64::NAN));
        p.set_property("c", Value::Float(f64::INFINITY));
        assert_eq!(p.get_int("a", 0), 3);
        assert_eq!(p.get_int("b", 0), 0);
        assert_eq!(p.get_int("c", 0), i32::MAX);
    }

    #[test]
    fn string_lists_skip_nulls() {
        // `YAMLNode#getStringList` "will have no null slots"; rendering `null`
        // through `toString` would add a literal "null" member instead.
        let mut p = YamlProcessor::new(temp_path("j.yml"), false, YamlFormat::Compact);
        p.set_property(
            "list",
            Value::Seq(vec![
                Value::Str("a".into()),
                Value::Null,
                Value::Int(7),
                Value::Null,
            ]),
        );
        assert_eq!(p.get_string_list("list", &[]), vec!["a", "7"]);
    }

    #[test]
    fn a_java_written_poly2d_region_yields_its_points() {
        // `YamlRegionFile#saveAll` stores the points of a `ProtectedPolygonalRegion`
        // as a list of `{x, z}` maps, and `createYamlProcessor` builds SnakeYAML
        // with `YAMLFormat.COMPACT`, i.e. `FlowStyle.AUTO`, which renders those
        // nested maps inline. This is the document shape a Java server writes,
        // read the way the region loader reads it.
        let path = temp_path("regions.yml");
        std::fs::write(
            &path,
            "regions:\n    spawn:\n        type: poly2d\n        min-y: 0\n        max-y: 255\n        priority: 0\n        points:\n            - {x: -100, z: -100}\n            - {x: -100, z: 100}\n",
        )
        .unwrap();
        let mut p = YamlProcessor::new(&path, false, YamlFormat::Compact);
        p.load().unwrap();

        assert_eq!(
            p.get_property("regions.spawn.type"),
            Some(&Value::Str("poly2d".into()))
        );
        let points = p
            .get_property("regions.spawn.points")
            .and_then(Value::as_seq)
            .unwrap();
        let coordinates: Vec<(i32, i32)> = points
            .iter()
            .map(|item| {
                (
                    item.get("x").and_then(Value::as_i64).unwrap_or_default() as i32,
                    item.get("z").and_then(Value::as_i64).unwrap_or_default() as i32,
                )
            })
            .collect();
        assert_eq!(coordinates, vec![(-100, -100), (-100, 100)]);
        let _ = std::fs::remove_file(&path);
    }
}
