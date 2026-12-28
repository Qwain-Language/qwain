//! The manifest profile accepts plain ASCII keys, quoted
//! paths and arrays of quoted paths. Reject unsupported TOML instead of
//! guessing what an unrecognised permission means.
use super::{modules, BTreeMap, BTreeSet, Result};
use crate::script::MAX_MODULE_FILES;

#[derive(Debug)]
pub struct Manifest {
    entry: String,
    entries: BTreeMap<String, String>,
    modules: Vec<String>,
    dependencies: BTreeMap<String, Vec<String>>,
    agent: Vec<String>,
}

impl Manifest {
    pub fn parse(source: &str) -> Result<Self> {
        if source.len() > crate::MAX_SOURCE {
            return Err("limit.manifest".into());
        }
        let source = source
            .strip_prefix('\u{feff}')
            .unwrap_or(source)
            .replace("\r\n", "\n");
        if source
            .chars()
            .any(|c| (c < ' ' && !matches!(c, '\n' | '\t')) || c == '\u{7f}')
        {
            return Err("manifest.control".into());
        }
        let mut parser = Parser {
            tail: &source,
            line: 1,
        };
        let mut sections = BTreeSet::new();
        let mut keys = BTreeSet::new();
        let mut section = "";
        let mut entry = None;
        let mut entries = BTreeMap::new();
        let mut modules = Vec::new();
        let mut dependencies = BTreeMap::<String, Vec<String>>::new();
        let mut dependency_files = 0;
        let mut agent = Vec::new();
        while parser.more() {
            if parser.take('[') {
                section = parser.key()?;
                if !matches!(section, "project" | "entries" | "agent" | "dependencies")
                    || !parser.take(']')
                {
                    return Err(parser.error("section"));
                }
                if !sections.insert(section) {
                    return Err(parser.error("duplicate_section"));
                }
            } else {
                let key = parser.key()?;
                if !keys.insert((section, key)) {
                    return Err(parser.error("duplicate_key"));
                }
                if !parser.take('=') {
                    return Err(parser.error("assignment"));
                }
                match (section, key) {
                    ("project", "entry") => entry = Some(parser.string()?),
                    ("project", "modules") => modules = parser.paths()?,
                    ("entries", name) if name != "default" && !name.starts_with('-') => {
                        entries.insert(name.into(), parser.string()?);
                    }
                    ("agent", "read") => agent = parser.paths()?,
                    ("dependencies", name) if crate::syntax::is_name(name) => {
                        let files = parser.paths()?;
                        if files.is_empty()
                            || device(name)
                            || dependencies
                                .keys()
                                .any(|key| key.eq_ignore_ascii_case(name))
                        {
                            return Err(parser.error("dependency"));
                        }
                        dependency_files += files.len();
                        if dependency_files >= MAX_MODULE_FILES {
                            return Err("limit.modules".into());
                        }
                        dependencies.insert(name.into(), files);
                    }
                    _ => return Err(parser.error("key")),
                }
            }
            parser.space();
            if !parser.tail.is_empty() && !parser.tail.starts_with(['#', '\n']) {
                return Err(parser.error("trailing"));
            }
        }
        let entry = entry.ok_or("manifest.missing_entry")?;
        if entries.len() + modules.len() + dependency_files + 1 > MAX_MODULE_FILES {
            return Err("limit.modules".into());
        }
        // Existing projects can still use vendor as an ordinary module directory.
        // Once pins are declared, every module there must be covered by the lock.
        if !dependencies.is_empty() {
            for path in std::iter::once(&entry)
                .chain(entries.values())
                .chain(&modules)
            {
                if path
                    .split('/')
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("vendor"))
                {
                    return Err(format!("manifest.unpinned {path}"));
                }
            }
            for (name, files) in &dependencies {
                modules.extend(files.iter().map(|file| format!("vendor/{name}/{file}")));
            }
        }
        let mut paths = BTreeSet::new();
        let mut names = BTreeSet::new();
        for path in std::iter::once(&entry)
            .chain(entries.values())
            .chain(&modules)
        {
            let name = modules::name(path)?;
            // Reject Windows device aliases and case-only collisions on every host.
            if name.split('.').any(device) {
                return Err(format!("manifest.device {path}"));
            }
            if !names.insert(name.to_ascii_lowercase()) {
                return Err(format!("manifest.duplicate {path}"));
            }
            paths.insert(path);
        }
        let mut shared = BTreeSet::new();
        for path in &agent {
            if !paths.contains(path) || !shared.insert(path) {
                return Err("manifest.agent_scope".into());
            }
        }
        Ok(Self {
            entry,
            entries,
            modules,
            dependencies,
            agent,
        })
    }

    pub fn entry(&self, name: Option<&str>) -> Result<&str> {
        match name {
            None | Some("default") => Ok(&self.entry),
            Some(key) => self
                .entries
                .get(key)
                .map(String::as_str)
                .ok_or_else(|| format!("manifest.unknown_entry {key}")),
        }
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        std::iter::once(("default", self.entry.as_str()))
            .chain(self.entries.iter().map(|(k, v)| (k.as_str(), v.as_str())))
    }

    pub fn modules(&self) -> impl Iterator<Item = &str> {
        self.modules.iter().map(String::as_str)
    }

    /// Only these relative file names may be copied from a local package.
    pub fn dependencies(&self) -> &BTreeMap<String, Vec<String>> {
        &self.dependencies
    }

    /// Validate a local directory before the host joins it with the project root.
    pub fn valid_package_dir(&self, dir: &str) -> bool {
        let valid = dir.len() <= 256
            && dir.split('/').all(|part| {
                !part.is_empty()
                    && part.len() <= 128
                    && !part.starts_with(['.', '-'])
                    && !part.ends_with('.')
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    && !device(part.split('.').next().unwrap())
            });
        if !valid {
            return false;
        }
        let lower = dir.to_ascii_lowercase();
        let first = lower.split('/').next().unwrap();
        !matches!(first, "vendor" | "qwain.toml" | "qwain.lock")
            && !self
                .entries()
                .map(|(_, p)| p)
                .chain(self.modules())
                .any(|path| {
                    let path = path.to_ascii_lowercase();
                    path == lower
                        || path.starts_with(&format!("{lower}/"))
                        || lower.starts_with(&format!("{path}/"))
                })
    }

    /// The agent view is independent of the selected entry and never follows imports.
    pub fn agent_files(&self) -> impl Iterator<Item = &str> {
        self.agent.iter().map(String::as_str)
    }
}

fn device(segment: &str) -> bool {
    let name = segment.to_ascii_uppercase();
    matches!(name.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || name.len() == 4
            && (name.starts_with("COM") || name.starts_with("LPT"))
            && name.as_bytes()[3].is_ascii_digit()
}

struct Parser<'a> {
    tail: &'a str,
    line: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, code: &str) -> String {
        format!("qwain.toml:{} manifest.{code}", self.line)
    }

    fn space(&mut self) {
        self.tail = self.tail.trim_start_matches([' ', '\t']);
    }

    fn take(&mut self, c: char) -> bool {
        self.space();
        if let Some(tail) = self.tail.strip_prefix(c) {
            self.tail = tail;
            true
        } else {
            false
        }
    }

    // Newlines and comments are legal between statements and inside arrays.
    fn more(&mut self) -> bool {
        loop {
            self.space();
            if self.tail.starts_with('#') {
                self.tail = &self.tail[self.tail.find('\n').unwrap_or(self.tail.len())..];
            }
            if !self.take('\n') {
                return !self.tail.is_empty();
            }
            self.line += 1;
        }
    }

    fn key(&mut self) -> Result<&'a str> {
        self.space();
        let n = self
            .tail
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            .count();
        if n == 0 || n > 128 {
            return Err(self.error("key"));
        }
        let (key, rest) = self.tail.split_at(n);
        self.tail = rest;
        Ok(key)
    }

    fn string(&mut self) -> Result<String> {
        self.space();
        let Some(q @ ('"' | '\'')) = self.tail.chars().next() else {
            return Err(self.error("path"));
        };
        let Some((path, rest)) = self.tail[1..].split_once(q) else {
            return Err(self.error("path"));
        };
        if path.is_empty() || path.len() > 262 || path.contains(['\\', '\n']) {
            return Err(self.error("path"));
        }
        self.tail = rest;
        Ok(path.into())
    }

    fn paths(&mut self) -> Result<Vec<String>> {
        if !self.take('[') {
            return Err(self.error("array"));
        }
        let mut values = Vec::new();
        loop {
            self.more();
            if self.take(']') {
                return Ok(values);
            }
            if values.len() == MAX_MODULE_FILES {
                return Err("limit.modules".into());
            }
            values.push(self.string()?);
            self.more();
            if self.take(']') {
                return Ok(values);
            }
            if !self.take(',') {
                return Err(self.error("array"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_preserves_order_comments_and_mixed_extensions() {
        let config = "\u{feff}# Лига\r\n[project] # default\r\nentry = 'src/main.qw'\r\n\
            modules = [\r\n  'data.qwain', # list\r\n \"cup/rules.qw\",\r\n]\r\n\
            [entries]\nlast-year = 'year.qw'\n[agent]\nread = ['cup/rules.qw']";
        let m = Manifest::parse(config).unwrap();
        assert_eq!(m.entry(None).unwrap(), "src/main.qw");
        assert_eq!(m.entry(Some("last-year")).unwrap(), "year.qw");
        assert_eq!(
            m.modules().collect::<Vec<_>>(),
            ["data.qwain", "cup/rules.qw"]
        );
        assert_eq!(m.agent_files().collect::<Vec<_>>(), ["cup/rules.qw"]);
        assert!(m.entry(Some("unknown")).is_err());
    }

    #[test]
    fn unsupported_syntax_and_unknown_access_keys_are_fatal() {
        for suffix in [
            "modules = ['x.qw' 'y.qw']",
            "modules = [,'a.qw']",
            "modules = [",
            "modules = [0]",
            "modules = 'a.qw'",
            "entry = 'other.qw'",
            "[project]",
            "[extra]",
            "[entries]\ndefault = 'two.qw'",
            "[agent]\nwrite = ['main.qw']",
            "[agent]\nread = ['*.qw']",
            "[agent]\nread = ['x.qw']",
            "[agent]\nread = ['main.qw','main.qw']",
            "[agent]\nread = [] # ok\nread = []",
            "[agent]\nread = [] suffix",
            "[agent]\nread = ['main.qw']\n[agent]",
            "a\u{0} = 7",
        ] {
            assert!(
                Manifest::parse(&format!("[project]\nentry='main.qw'\n{suffix}")).is_err(),
                "{suffix}"
            );
        }
        let m = Manifest::parse("[project]\nentry='main.qw'").unwrap();
        assert_eq!(m.agent_files().count(), 0);
        assert!(Manifest::parse("[project]\nmodules=[]").is_err());
        assert_eq!(
            Manifest::parse(&" ".repeat(crate::MAX_SOURCE + 1)).unwrap_err(),
            "limit.manifest"
        );
    }

    #[test]
    fn packages_expand_closed_module_lists_without_extending_the_agent_view() {
        let m = Manifest::parse("[project]\nentry='main.qw'\nmodules=['offer.qw']\n[dependencies]\npostage=['price.qwain','zone/rates.qw']\n[agent]\nread=['offer.qw']").unwrap();
        assert_eq!(
            m.modules().collect::<Vec<_>>(),
            [
                "offer.qw",
                "vendor/postage/price.qwain",
                "vendor/postage/zone/rates.qw"
            ]
        );
        assert_eq!(m.agent_files().collect::<Vec<_>>(), ["offer.qw"]);
        assert!(m.valid_package_dir("packages/postage-0.1.0"));
        for dir in [
            "",
            "/tmp",
            "a//b",
            "a/../tmp",
            "C:/work",
            "C:temp",
            "libs/con.txt",
            "foo.",
            ".git",
            "a\\b",
            "VENDOR/lib",
            "MAIN.QW/extra",
            "qwain.lock",
        ] {
            assert!(!m.valid_package_dir(dir), "{dir}");
        }
        for suffix in [
            "x=[]",
            "x=['../main.qw']",
            "x=['CON/x.qwain']",
            "x=['bad.txt']",
            "x=['f.qw','F.qwain']",
            "x=['a.qw']\nX=['b.qw']",
            "bad-name=['a.qw']",
            "a=['a.qw']\n[agent]\nread=['a.qw']",
        ] {
            assert!(
                Manifest::parse(&format!(
                    "[project]\nentry='main.qw'\n[dependencies]\n{suffix}"
                ))
                .is_err(),
                "{suffix}"
            );
        }
        assert!(Manifest::parse(
            "[project]\nentry='main.qw'\nmodules=['Vendor/x.qw']\n[dependencies]\nx=['a.qw']"
        )
        .is_err());
    }

    #[test]
    fn source_paths_are_unambiguous_and_portable() {
        for path in [
            "../secret.qw",
            "a/../x.qw",
            "a//x.qw",
            "/main.qw",
            "C:/main.qw",
            "a\\b.qw",
            "x.qw:ads",
            "x.txt",
            "std/math.qw",
            "CON.qw",
            "x/LpT2/y.qw",
            "aux.qwain",
            "main.qwain",
            "MaIn.qw",
        ] {
            let text = format!("[project]\nentry='main.qw'\nmodules=['{path}']");
            assert!(Manifest::parse(&text).is_err(), "{path}");
        }
        let paths = (0..MAX_MODULE_FILES)
            .map(|i| format!("'m{i}.qw',"))
            .collect::<String>();
        let text = format!("[project]\nentry='main.qw'\nmodules=[{paths}]");
        assert_eq!(Manifest::parse(&text).unwrap_err(), "limit.modules");
    }
}
