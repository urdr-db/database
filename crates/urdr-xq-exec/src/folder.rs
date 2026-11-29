//! Folders as collections (decision `folder-collections`): a `file:` URI
//! given to `fn:collection` or `fn:uri-collection` names a folder, and
//! the collection is the files in it, in name order.
//!
//! ```text
//! file:///data/letters                        the files named *.xml
//! file:///data/letters?select=1848-*.xml      those whose name matches
//! file:///data/letters?select=*.xml&recurse=yes   and those in its folders
//! ```
//!
//! This module reads such a URI and walks the folder through a listing
//! the host gives, so every host reads folders by the same rules and
//! keeps its own say on which folders may be read. It opens no file
//! itself.

use std::path::{Path, PathBuf};

use urdr_xq_plan::Span;

use crate::{DynamicError, FileEntry};

/// The pattern of a folder collection without `select`.
const DEFAULT_SELECT: &str = "*.xml";

/// How deep `recurse=yes` goes before the walk gives up: far below any
/// real tree of folders, and no symbolic link is followed, so only a
/// tree made to be this deep reaches it.
const MAX_DEPTH: usize = 128;

/// A `file:` collection URI: a folder and which of its files to take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderCollection {
    /// The folder.
    pub folder: PathBuf,
    /// The pattern a file's name must match whole: `*` stands for any
    /// run of characters, `?` for one, everything else for itself.
    pub select: String,
    /// Whether the folders in the folder are gone into.
    pub recurse: bool,
}

impl FolderCollection {
    /// Reads the collection URI `uri`. `None` if it is not a `file:` URI:
    /// it names something else, which is the host's to say.
    ///
    /// # Errors
    /// `FODC0004` for a `file:` URI that does not name a folder this way:
    /// not `file:///absolute/path`, a fragment, a parameter other than
    /// `select` and `recurse`, a parameter given twice, or a value that
    /// is not valid.
    #[must_use]
    pub fn parse(uri: &str) -> Option<Result<Self, DynamicError>> {
        crate::file::is_file_uri(uri).then(|| Self::parse_file(uri))
    }

    fn parse_file(uri: &str) -> Result<Self, DynamicError> {
        let invalid = |why: String| {
            DynamicError::w3c(
                "FODC0004",
                format!("'{uri}' is not a folder collection: {why}"),
                Span::default(),
            )
        };
        if uri.contains('#') {
            return Err(invalid("a collection URI has no fragment".into()));
        }
        let (location, query) = match uri.split_once('?') {
            Some((l, q)) => (l, Some(q)),
            None => (uri, None),
        };
        let folder = crate::file_uri_path(location)
            .ok_or_else(|| invalid("name the folder as file:///absolute/path".into()))?;
        let mut select = None;
        let mut recurse = None;
        for parameter in query
            .unwrap_or("")
            .split(['&', ';'])
            .filter(|p| !p.is_empty())
        {
            let (name, value) = parameter.split_once('=').unwrap_or((parameter, ""));
            let value = crate::file::percent_decode(value)
                .ok_or_else(|| invalid(format!("the value of {name} has a bad escape")))?;
            match name {
                "select" => {
                    if value.is_empty() || value.contains(['/', '\\', '\0']) {
                        return Err(invalid(
                            "select is a pattern for file names, such as *.xml, without folders"
                                .into(),
                        ));
                    }
                    if select.replace(value).is_some() {
                        return Err(invalid("select is given twice".into()));
                    }
                }
                "recurse" => {
                    let yes = match value.as_str() {
                        "yes" => true,
                        "no" => false,
                        _ => return Err(invalid("recurse is yes or no".into())),
                    };
                    if recurse.replace(yes).is_some() {
                        return Err(invalid("recurse is given twice".into()));
                    }
                }
                _ => {
                    return Err(invalid(format!(
                        "the parameter {name} is not offered; a folder collection takes \
                         select and recurse"
                    )));
                }
            }
        }
        Ok(Self {
            folder,
            select: select.unwrap_or_else(|| DEFAULT_SELECT.to_owned()),
            recurse: recurse.unwrap_or(false),
        })
    }

    /// Whether a file named `name` is in the collection.
    #[must_use]
    pub fn selects(&self, name: &str) -> bool {
        let pattern: Vec<char> = self.select.chars().collect();
        let name: Vec<char> = name.chars().collect();
        // Where the pattern and the name stand, and where to go back to:
        // the last `*` and the place in the name it was first tried at.
        let (mut p, mut n) = (0, 0);
        let mut star: Option<(usize, usize)> = None;
        while n < name.len() {
            match pattern.get(p) {
                Some('*') => {
                    star = Some((p, n));
                    p += 1;
                }
                Some(&c) if c == '?' || c == name[n] => {
                    p += 1;
                    n += 1;
                }
                _ => match star {
                    // The `*` takes one more character.
                    Some((sp, sn)) => {
                        star = Some((sp, sn + 1));
                        p = sp + 1;
                        n = sn + 1;
                    }
                    None => return false,
                },
            }
        }
        pattern[p..].iter().all(|&c| c == '*')
    }

    /// The `file:` URIs of the collection's files, in the order of their
    /// paths: the plain files of the folder that `select` matches, and
    /// with `recurse=yes` those of the folders in it. `list` gives the
    /// entries of a folder. A symbolic link is left out, file or folder,
    /// so the collection stays within the folder it names.
    ///
    /// # Errors
    /// What `list` fails with; `FODC0002` for folders nested deeper than
    /// the walk goes.
    pub fn uris(
        &self,
        list: &mut dyn FnMut(&Path) -> Result<Vec<FileEntry>, DynamicError>,
    ) -> Result<Vec<String>, DynamicError> {
        let mut out = Vec::new();
        self.walk(&self.folder, 0, list, &mut out)?;
        Ok(out)
    }

    fn walk(
        &self,
        folder: &Path,
        depth: usize,
        list: &mut dyn FnMut(&Path) -> Result<Vec<FileEntry>, DynamicError>,
        out: &mut Vec<String>,
    ) -> Result<(), DynamicError> {
        if depth > MAX_DEPTH {
            return Err(DynamicError::w3c(
                "FODC0002",
                format!(
                    "the folders under '{}' are nested more than {MAX_DEPTH} deep",
                    self.folder.display()
                ),
                Span::default(),
            ));
        }
        let mut entries = list(folder)?;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        for entry in entries.iter().filter(|e| !e.link) {
            let path = folder.join(&entry.name);
            if entry.file {
                if self.selects(&entry.name) {
                    out.push(crate::file::path_uri(&path));
                }
            } else if entry.folder && self.recurse {
                self.walk(&path, depth + 1, list, out)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn parsed(uri: &str) -> FolderCollection {
        FolderCollection::parse(uri).unwrap().unwrap()
    }

    fn refused(uri: &str) -> String {
        let e = FolderCollection::parse(uri).unwrap().unwrap_err();
        assert_eq!(e.code, "FODC0004", "{uri}");
        e.message
    }

    #[test]
    fn uris_are_read() {
        // Anything but a file: URI is the host's.
        assert!(FolderCollection::parse("db/letters").is_none());
        assert!(FolderCollection::parse("https://example.org/a?select=*.xml").is_none());
        let plain = parsed("file:///data/letters");
        assert_eq!(plain.folder, PathBuf::from("/data/letters"));
        assert_eq!((plain.select.as_str(), plain.recurse), ("*.xml", false));
        // A trailing slash, which a relative reference such as
        // `.?select=...` resolves to, names the same folder.
        let c = parsed("file:///data/my%20letters/?select=1848-*.xml&recurse=yes");
        assert_eq!(c.folder, PathBuf::from("/data/my letters/"));
        assert_eq!((c.select.as_str(), c.recurse), ("1848-*.xml", true));
        assert_eq!(
            parsed("FILE:/data?recurse=no;select=a%3F.xml").select,
            "a?.xml"
        );
        for (uri, why) in [
            ("file:///data#x", "fragment"),
            ("file:data", "file:///absolute/path"),
            ("file://host/data", "file:///absolute/path"),
            ("file:///data?select=", "pattern"),
            ("file:///data?select=a/*.xml", "pattern"),
            ("file:///data?select=*.xml&select=*.xsl", "twice"),
            ("file:///data?recurse=true", "yes or no"),
            ("file:///data?recurse=yes&recurse=yes", "twice"),
            ("file:///data?select=%zz", "bad escape"),
            ("file:///data?on-error=ignore", "on-error is not offered"),
            ("file:///data?xinclude=yes", "xinclude is not offered"),
        ] {
            let message = refused(uri);
            assert!(message.contains(why), "{uri}: {message}");
        }
    }

    #[test]
    fn patterns_match_whole_names() {
        let with = |select: &str| FolderCollection {
            folder: PathBuf::from("/d"),
            select: select.to_owned(),
            recurse: false,
        };
        for (pattern, name, expected) in [
            ("*.xml", "a.xml", true),
            ("*.xml", ".xml", true),
            ("*.xml", "a.xml.bak", false),
            ("*.xml", "a.XML", false),
            ("*", "", true),
            ("*", "anything at all", true),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("a?c", "aé c", false),
            ("a?c", "aéc", true),
            ("merge-097-*.xml", "merge-097-A.xml", true),
            ("merge-097-*.xml", "merge-097.xml", false),
            ("*a*b*", "xxaxxbxx", true),
            ("*a*b*", "xxbxxaxx", false),
            ("a*a", "aa", true),
            ("a*a", "a", false),
            ("**.x**", "q.x", true),
            ("a.xml", "a.xml", true),
            ("a.xml", "aXxml", false),
            ("[ab].xml", "a.xml", false),
            ("[ab].xml", "[ab].xml", true),
        ] {
            assert_eq!(
                with(pattern).selects(name),
                expected,
                "{pattern} on {name:?}"
            );
        }
    }

    /// A tree of folders in memory: a path and its entries.
    fn lister(
        tree: &'static [(&'static str, &'static [(&'static str, char)])],
    ) -> impl FnMut(&Path) -> Result<Vec<FileEntry>, DynamicError> {
        move |path: &Path| {
            // On Windows `/d` joined with `sub` is `/d\sub`.
            let at = path.to_string_lossy().replace('\\', "/");
            let at = at.trim_end_matches('/');
            let (_, entries) = tree.iter().find(|(p, _)| *p == at).ok_or_else(|| {
                DynamicError::w3c("FODC0002", format!("no folder {at}"), Span::default())
            })?;
            Ok(entries
                .iter()
                .map(|(name, kind)| FileEntry {
                    name: (*name).to_owned(),
                    folder: matches!(kind, 'd' | 'D'),
                    file: matches!(kind, 'f' | 'F'),
                    link: kind.is_ascii_uppercase(),
                    size: 0,
                    modified: None,
                })
                .collect())
        }
    }

    #[test]
    fn folders_are_walked_in_path_order_without_links() {
        const TREE: &[(&str, &[(&str, char)])] = &[
            (
                "/d",
                &[
                    ("z.xml", 'f'),
                    ("sub", 'd'),
                    ("a b.xml", 'f'),
                    ("notes.txt", 'f'),
                    ("linked.xml", 'F'),
                    ("linked", 'D'),
                    ("pipe.xml", 'p'),
                    ("m.xml", 'f'),
                ],
            ),
            ("/d/sub", &[("c.xml", 'f'), ("deeper", 'd'), ("c.txt", 'f')]),
            ("/d/sub/deeper", &[("d.xml", 'f')]),
            ("/d/linked", &[("never.xml", 'f')]),
        ];
        let uris = |uri: &str| parsed(uri).uris(&mut lister(TREE)).unwrap();
        assert_eq!(
            uris("file:///d"),
            ["file:///d/a%20b.xml", "file:///d/m.xml", "file:///d/z.xml"]
        );
        assert_eq!(uris("file:///d/?select=*.txt"), ["file:///d/notes.txt"]);
        assert_eq!(
            uris("file:///d?recurse=yes"),
            [
                "file:///d/a%20b.xml",
                "file:///d/m.xml",
                "file:///d/sub/c.xml",
                "file:///d/sub/deeper/d.xml",
                "file:///d/z.xml"
            ]
        );
        assert_eq!(uris("file:///d?select=nothing"), Vec::<String>::new());
        // A folder that cannot be listed fails the collection.
        let e = parsed("file:///nowhere")
            .uris(&mut lister(TREE))
            .unwrap_err();
        assert_eq!(e.code, "FODC0002");
    }
}
