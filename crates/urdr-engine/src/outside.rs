//! Files a query reads from the folders the server opens to queries, and
//! documents it fetches from the hosts the server opens (P1-21,
//! architecture invariant 15): `fn:doc`, `fn:doc-available`,
//! `fn:unparsed-text` (with `-lines` and `-available`) and `fn:json-doc`
//! on `file:`, `https:` and `http:` URIs.
//!
//! A fetch needs the `network` grant and a host the server opens
//! ([`Sandbox::url`]): over `https:`, from public addresses, unless the
//! server names the host exactly; plain `http:` only to a host listed as
//! `http://name`. It goes through the engine's own downloader
//! ([`crate::fetch`]), which checks every redirect and every address the
//! host name resolves to the same way, and gives up after
//! [`DEFAULT_TIMEOUT`] or past the query's memory limit (32 MiB without
//! one).
//!
//! Every read asks the [`Sandbox`] first and uses only the path it gives
//! back: the user needs the `files` grant, and the file must lie in a
//! folder the server opens and outside the server's own (its `..` and
//! symbolic links resolved). Only plain files are read, never devices or
//! pipes, and none larger than the query's memory limit.
//!
//! Files are named with `file:` URIs only (`file:///data/a.xml`): a URI
//! without a scheme names a stored database, collection or document
//! (decision `collection-uris`).
//!
//! Each file or document is read when the query first asks for it, and an
//! XML one is read once per query: the same URI gives the same document
//! node. No external entity or DTD of one is read.
//!
//! The threads of a query may read different files at the same time
//! (decision `late-reads`, "Several at once"), so an XML document stands
//! among the trees of the query by its URI ([`urdr_xdm::Place::named`]),
//! not by when it was read, and two threads that ask for the same one
//! get one read. Documents fetched from a host are still asked for by
//! one turn of a loop after the other
//! ([`Outside::reads_out_of_turn`]).

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use std::net::IpAddr;
use std::time::Instant;

use urdr_security::access::AccessControl;
use urdr_security::sandbox::{FileError, Sandbox};
use urdr_security::schema_sites::{DEFAULT_MAX_FILE_BYTES, DEFAULT_TIMEOUT, SchemaUrl};

use crate::error::{EngineError, ErrorCode};
use crate::fetch::{Gate, SchemaTls};
use urdr_security::access::AccessError;
use urdr_xdm::{NodeHandle, Place, TreeId};
use urdr_xml_parse::{ParseOptions, divide};
use urdr_xq_exec::{DynamicError, FileData, FileEntry, Interrupt, Reservation};
use urdr_xq_plan::Span;

/// What reading an XML file gave.
type Parsed = Result<urdr_xdm::SentNode, DynamicError>;

/// One XML document of the table, with the memory it holds for the rest
/// of the query: empty until the first thread that asks for it has read
/// it, which the others that ask meanwhile wait for.
type Slot = Arc<Mutex<Option<(Parsed, Option<Reservation>)>>>;

/// The files one query may read, and the XML documents it has read.
#[derive(Debug)]
pub(crate) struct Outside {
    sandbox: Arc<Sandbox>,
    access: Arc<AccessControl>,
    user: String,
    /// The query's memory limit: no file read may be larger.
    max_bytes: Option<usize>,
    /// TLS for `https:` fetches, from the program that embeds the engine.
    tls: Option<Arc<dyn SchemaTls>>,
    /// The query's interrupt, which file bytes are counted against
    /// ([`Outside::count_memory_in`]).
    interrupt: OnceLock<Interrupt>,
    /// The XML documents read so far, by URI.
    docs: Mutex<HashMap<String, Slot>>,
    /// The place the documents stand under, each by its URI: taken when
    /// the query begins.
    under: Place,
}

/// Why a file could not be read.
enum Failure {
    /// Not a `file:` URI this server can read.
    BadUri(String),
    /// Not open to this user's queries, missing, or not a plain file.
    Unreadable(String),
    /// Larger than the query's memory limit.
    TooLarge(String),
    /// Over the query's memory limit together with what it holds: the
    /// query is stopped.
    Total(DynamicError),
}

/// The error the text resource functions raise for a URI that names no
/// text resource: anything but a `file:`, `https:` or `http:` URI.
pub(crate) fn no_text(uri: &str) -> DynamicError {
    DynamicError::w3c(
        "FOUT1170",
        format!(
            "there is no text resource '{uri}': name a file with a file: URI, \
             or a web resource with an https: or http: URI"
        ),
        Span::default(),
    )
}

/// Whether `uri` has the `file:` scheme, in any case.
pub(crate) fn is_file_uri(uri: &str) -> bool {
    has_scheme(uri, "file:")
}

/// Whether `uri` has the `https:` or `http:` scheme, in any case.
pub(crate) fn is_web_uri(uri: &str) -> bool {
    has_scheme(uri, "https:") || has_scheme(uri, "http:")
}

fn has_scheme(uri: &str, scheme: &str) -> bool {
    uri.get(..scheme.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
}

/// The query sandbox as a gate for the downloader.
struct QueryGate<'a> {
    outside: &'a Outside,
}

impl Gate for QueryGate<'_> {
    fn check(&self, url: &str) -> Result<SchemaUrl, EngineError> {
        let o = self.outside;
        o.sandbox
            .url(&o.access, &o.user, url)
            .map(|q| q.url)
            .map_err(|e| EngineError::new(ErrorCode::PERM0001, e.to_string()))
    }

    fn address(&self, url: &SchemaUrl, address: IpAddr) -> Result<(), EngineError> {
        let o = self.outside;
        o.sandbox
            .url(&o.access, &o.user, &url.url)
            .and_then(|q| q.check_address(address))
            .map_err(|e| EngineError::new(ErrorCode::PERM0001, e.to_string()))
    }

    fn failed(&self, url: &str, why: &dyn std::fmt::Display) -> EngineError {
        EngineError::new(ErrorCode::PERM0001, format!("cannot fetch {url}: {why}"))
    }
}

impl Outside {
    pub(crate) fn new(
        sandbox: Arc<Sandbox>,
        access: Arc<AccessControl>,
        user: &str,
        max_bytes: Option<usize>,
        tls: Option<Arc<dyn SchemaTls>>,
    ) -> Self {
        Outside {
            sandbox,
            access,
            user: user.to_owned(),
            max_bytes,
            tls,
            interrupt: OnceLock::new(),
            docs: Mutex::default(),
            under: Place::for_division(),
        }
    }

    /// Counts the bytes of the files the query reads against `interrupt`'s
    /// memory limit, together with everything else the query holds. The
    /// first call wins.
    pub(crate) fn count_memory_in(&self, interrupt: &Interrupt) {
        let _ = self.interrupt.set(interrupt.clone());
    }

    /// `Some(outside)` if `uri` is a `file:`, `https:` or `http:` URI,
    /// for `outside` to read; `None` for any other URI. Such a URI with no
    /// `outside` (a query run without one) cannot be read.
    pub(crate) fn for_uri<'a>(
        outside: Option<&'a Outside>,
        uri: &str,
    ) -> Result<Option<&'a Outside>, DynamicError> {
        if !is_file_uri(uri) && !is_web_uri(uri) {
            return Ok(None);
        }
        outside.map(Some).ok_or_else(|| {
            DynamicError::w3c(
                "FODC0002",
                format!("cannot read '{uri}': no files are open to this query"),
                Span::default(),
            )
        })
    }

    /// Whether [`Self::doc`] gives the same for `uri`, and leaves the
    /// same behind, whichever thread of the query calls it first and
    /// whatever the others read meanwhile: so for a file. A document
    /// fetched from a host is asked for where one thread would ask, one
    /// turn of a loop after the other: a host sees the requests of a
    /// query in one order, and never several at once.
    pub(crate) fn reads_out_of_turn(uri: &str) -> bool {
        !is_web_uri(uri)
    }

    /// The node [`Self::doc`] gave for `uri`, if the query has read it:
    /// nothing is read and nothing is checked again. A document another
    /// thread is reading now is not at hand yet.
    pub(crate) fn at_hand(&self, uri: &str) -> Option<NodeHandle> {
        let slot = {
            let docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(docs.get(uri)?)
        };
        let slot = slot.try_lock().ok()?;
        let (got, _) = slot.as_ref()?;
        got.as_ref().ok().map(urdr_xdm::SentNode::to_local)
    }

    /// The document node of the XML file `uri`, for `fn:doc`: the same
    /// node every time within the query. A thread that asks for a
    /// document another is reading waits for that read.
    pub(crate) fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        let slot = {
            let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(docs.entry(uri.to_owned()).or_default())
        };
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((got, _)) = &*slot {
            return got
                .as_ref()
                .map(urdr_xdm::SentNode::to_local)
                .map_err(Clone::clone);
        }
        // The document is the same tree whichever thread reads it: it
        // stands by its URI, the scope the thread is in does not count
        // it, and it is not counted as a tree this thread made. What a
        // thread does next must not depend on whether it or another
        // read the document.
        let made = TreeId::made_here();
        let parsed = {
            let _at = Place::enter(&self.under.named(uri));
            self.parse(uri)
        };
        TreeId::made_here_back(made);
        let (got, held) = match parsed {
            Ok((node, held)) => (Ok(node), held),
            Err(e) => (Err(e), None),
        };
        // Kept in the form that crosses threads: the threads of a query
        // read the same table.
        let kept = got.as_ref().map(NodeHandle::to_sent).map_err(Clone::clone);
        *slot = Some((kept, held));
        got
    }

    /// The document node of `uri`, with the memory it holds. While the
    /// file is read and parsed, the query counts its bytes and an
    /// estimate of the tree and of what the parser holds meanwhile
    /// ([`parsing`]), from before the file is read, so a file too large
    /// for the query's memory is not read at all; once it is parsed, only
    /// the tree, at its own size ([`urdr_xml_parse::Tree::heap_bytes`]).
    fn parse(&self, uri: &str) -> Result<(NodeHandle, Option<Reservation>), DynamicError> {
        let (bytes, mut held) = self.read(uri, parsing).map_err(|f| match f {
            Failure::BadUri(why) => error("FODC0005", why),
            Failure::Unreadable(why) => error("FODC0002", why),
            Failure::TooLarge(why) => limit(why),
            Failure::Total(e) => e,
        })?;
        let options = ParseOptions {
            base_uri: Some(uri),
            ..ParseOptions::default()
        };
        // A large document is read in parts side by side, on threads
        // the run has free under its own number and the server's
        // (`urdr_xq_exec::lend_threads`). The tree is the one a single
        // reader builds, and the threads are back before the run goes on.
        let lent = urdr_xq_exec::lend_threads(divide::threads_for(bytes.len()).saturating_sub(1));
        if let Some(r) = &mut held {
            // As many parts as there are readers now.
            let estimate = urdr_xq_exec::parse_estimate(bytes.len());
            let parts = if lent.count() > 0 { estimate / 4 } else { 0 };
            r.resize(
                bytes.len().saturating_add(estimate).saturating_add(parts),
                Span::default(),
            )?;
        }
        let tree = divide::parse_tree_on(&bytes, options, 1 + lent.count())
            .map_err(|e| error("FODC0002", format!("cannot read '{uri}' as XML: {e}")))?;
        drop(lent);
        drop(bytes);
        if let Some(r) = &mut held {
            r.resize(tree.heap_bytes(), Span::default())?;
        }
        Ok((tree.root_handle(), held))
    }

    /// The bytes of the file `uri`, for `fn:json-doc` and the external
    /// entities of `fn:parse-xml`.
    pub(crate) fn bytes(&self, uri: &str) -> Result<Vec<u8>, DynamicError> {
        self.read(uri, nothing_more)
            .map(|(bytes, _)| bytes)
            .map_err(text_error)
    }

    /// The text of the file `uri`, for `fn:unparsed-text`: decoded by its
    /// byte order mark, else by `encoding`, else by the encoding an XML
    /// declaration at its start names, else as UTF-8.
    pub(crate) fn text(&self, uri: &str, encoding: Option<&str>) -> Result<String, DynamicError> {
        // An unknown encoding is an error even when the file has a byte
        // order mark.
        let named = match encoding {
            Some(label) => Some(encoding_for(label).ok_or_else(|| {
                error(
                    "FOUT1190",
                    format!("the encoding '{label}' is not supported"),
                )
            })?),
            None => None,
        };
        let (bytes, _held) = self.read(uri, nothing_more).map_err(text_error)?;
        // With no encoding asked for, a file that starts with an XML
        // declaration is read as it declares (one of the heuristics
        // F&O 3.1 section 14.8.5 leaves to the processor).
        let named = named.or_else(|| {
            // Bytes that read as ASCII are not UTF-16, whatever they say.
            urdr_xml_parse::declared_encoding(&bytes)
                .and_then(|label| encoding_for(&label))
                .filter(|e| *e != encoding_rs::UTF_16BE && *e != encoding_rs::UTF_16LE)
        });
        decode(&bytes, named).ok_or_else(|| {
            error(
                "FOUT1190",
                format!("'{uri}' is not text in the expected encoding"),
            )
        })
    }

    /// Reads the file `uri` if the sandbox allows it, and counts its
    /// bytes against the query's memory until the reservation it gives is
    /// dropped, with `more(size)` bytes more for what the caller makes
    /// of them: counted before a file is read, so one whose size says it
    /// will not fit is not read.
    fn read(&self, uri: &str, more: More) -> Result<(Vec<u8>, Option<Reservation>), Failure> {
        if is_web_uri(uri) {
            self.fetch(uri, more)
        } else {
            self.read_file(uri, more)
        }
    }

    /// Fetches `uri` from a host the sandbox opens, and counts its bytes
    /// against the query's memory.
    fn fetch(&self, uri: &str, more: More) -> Result<(Vec<u8>, Option<Reservation>), Failure> {
        let max = self.max_bytes.map_or(DEFAULT_MAX_FILE_BYTES, |m| m as u64);
        let fetched = crate::fetch::get(
            &QueryGate { outside: self },
            self.tls.as_ref(),
            uri,
            Instant::now() + DEFAULT_TIMEOUT,
            max,
        )
        .map_err(|e| Failure::Unreadable(format!("cannot read '{uri}': {}", e.message)))?;
        let reservation = match self.interrupt.get() {
            Some(i) => Some(
                i.reserve(
                    fetched
                        .bytes
                        .len()
                        .saturating_add(more(fetched.bytes.len())),
                    Span::default(),
                )
                .map_err(Failure::Total)?,
            ),
            None => None,
        };
        Ok((fetched.bytes, reservation))
    }

    /// Reads the file `uri` if the sandbox allows it.
    fn read_file(&self, uri: &str, more: More) -> Result<(Vec<u8>, Option<Reservation>), Failure> {
        let path = urdr_xq_exec::file_uri_path(uri).ok_or_else(|| {
            Failure::BadUri(format!(
                "'{uri}' is not a file URI this server can read: use file:///absolute/path"
            ))
        })?;
        self.read_path(&path, uri, more)
    }

    /// Reads the file `path`, named `uri` in messages, if the sandbox
    /// allows it.
    fn read_path(
        &self,
        path: &Path,
        uri: &str,
        more: More,
    ) -> Result<(Vec<u8>, Option<Reservation>), Failure> {
        let unreadable = |why: String| Failure::Unreadable(format!("cannot read '{uri}': {why}"));
        // Opened from the allowed folder down without following links, so
        // nothing swapped in since the check can lead out of it.
        let (file, _) = self
            .sandbox
            .open_file(&self.access, &self.user, path)
            .map_err(|e| unreadable(e.to_string()))?;
        let size = file
            .metadata()
            .map_err(|e| unreadable(e.to_string()))?
            .len();
        let too_large = |size: u64, max: usize| {
            Failure::TooLarge(format!(
                "'{uri}' is {size} bytes, over the query memory limit of {max} bytes"
            ))
        };
        if let Some(max) = self.max_bytes
            && size > max as u64
        {
            return Err(too_large(size, max));
        }
        // Counted with what the query already holds: many files that each
        // fit may not fit together.
        let over = |e: DynamicError| Failure::Total(e);
        let len = usize::try_from(size).unwrap_or(usize::MAX);
        let counted = len.saturating_add(more(len));
        let mut reservation = match self.interrupt.get() {
            Some(i) => Some(i.reserve(counted, Span::default()).map_err(|e| {
                match self.max_bytes {
                    // Said in full when it is what the caller makes of
                    // the file that does not fit.
                    Some(max) if counted > len && e.code == "LIMT0001" => {
                        Failure::TooLarge(format!(
                            "'{uri}' is {size} bytes; read as XML it takes about {counted} bytes \
                         of memory, more than the query has left of its limit of {max} bytes"
                        ))
                    }
                    _ => over(e),
                }
            })?),
            None => None,
        };
        let cap = self.max_bytes.map_or(u64::MAX, |m| m as u64 + 1);
        // Room for the whole file at once: a list that grows as it is
        // read would, for a moment, take half as much again.
        let mut bytes = Vec::new();
        let _ = bytes.try_reserve_exact(len.saturating_add(1));
        file.take(cap)
            .read_to_end(&mut bytes)
            .map_err(|e| unreadable(e.to_string()))?;
        if let Some(max) = self.max_bytes
            && bytes.len() > max
        {
            return Err(too_large(bytes.len() as u64, max));
        }
        // The file may have grown since its size was read.
        if let Some(r) = &mut reservation
            && let Some(more) = (bytes.len() as u64).checked_sub(size).filter(|m| *m > 0)
        {
            r.grow(usize::try_from(more).unwrap_or(usize::MAX), Span::default())
                .map_err(over)?;
        }
        Ok((bytes, reservation))
    }
}

/// Folders as collections (decision `folder-collections`).
impl Outside {
    /// The `file:` URIs of the files of the folder collection `uri`, for
    /// `fn:uri-collection`, and for `fn:collection` to read with
    /// [`Self::doc`]. Every folder is listed through the sandbox, as
    /// `file:list` lists it: the user needs the `files` grant and the
    /// folder must lie in one the server opens. Nothing is read here.
    pub(crate) fn folder_uris(
        &self,
        uri: &str,
        folder: &urdr_xq_exec::FolderCollection,
    ) -> Result<Vec<String>, DynamicError> {
        folder.uris(&mut |path| {
            self.sandbox
                .list(&self.access, &self.user, path)
                .map(|l| l.into_iter().map(file_entry).collect())
                .map_err(|e| {
                    error(
                        "FODC0002",
                        format!("cannot read the collection '{uri}': {e}"),
                    )
                })
        })
    }
}

/// The EXPath File functions (`file:exists`, `file:list`,
/// `file:read-text` and their relatives) on absolute paths, through the
/// same sandbox as `file:` URIs.
impl Outside {
    pub(crate) fn file_entry(&self, path: &Path) -> Result<Option<FileEntry>, DynamicError> {
        self.sandbox
            .entry(&self.access, &self.user, path)
            .map(|e| e.map(file_entry))
            .map_err(|e| file_error(&e))
    }

    pub(crate) fn file_list(&self, path: &Path) -> Result<Vec<FileEntry>, DynamicError> {
        self.sandbox
            .list(&self.access, &self.user, path)
            .map(|l| l.into_iter().map(file_entry).collect())
            .map_err(|e| file_error(&e))
    }

    pub(crate) fn file_bytes(&self, path: &Path) -> Result<Vec<u8>, DynamicError> {
        match self.file_entry(path)? {
            None => {
                return Err(DynamicError::file(
                    "not-found",
                    format!("{} does not exist", path.display()),
                    Span::default(),
                ));
            }
            Some(e) if e.folder => {
                return Err(DynamicError::file(
                    "is-dir",
                    format!("{} is a folder", path.display()),
                    Span::default(),
                ));
            }
            Some(_) => {}
        }
        let name = path.display().to_string();
        self.read_path(path, &name, nothing_more)
            .map(|(bytes, _)| bytes)
            .map_err(|f| match f {
                Failure::BadUri(why) | Failure::Unreadable(why) => {
                    DynamicError::file("io-error", why, Span::default())
                }
                Failure::TooLarge(why) => limit(why),
                Failure::Total(e) => e,
            })
    }

    pub(crate) fn file_text(
        &self,
        path: &Path,
        encoding: &str,
        fallback: bool,
    ) -> Result<String, DynamicError> {
        let named = encoding_for(encoding).ok_or_else(|| {
            DynamicError::file(
                "unknown-encoding",
                format!("the encoding '{encoding}' is not supported"),
                Span::default(),
            )
        })?;
        let bytes = self.file_bytes(path)?;
        let (named, bom) = encoding_rs::Encoding::for_bom(&bytes).unwrap_or((named, 0));
        let bytes = &bytes[bom..];
        let bad = || {
            DynamicError::file(
                "io-error",
                format!(
                    "{} is not text in {}, or holds characters XML cannot hold",
                    path.display(),
                    named.name()
                ),
                Span::default(),
            )
        };
        let text = if fallback {
            named.decode_without_bom_handling(bytes).0.into_owned()
        } else {
            named
                .decode_without_bom_handling_and_without_replacement(bytes)
                .ok_or_else(bad)?
                .into_owned()
        };
        if text.chars().all(xml_char) {
            Ok(text)
        } else if fallback {
            Ok(text
                .chars()
                .map(|c| if xml_char(c) { c } else { '\u{FFFD}' })
                .collect())
        } else {
            Err(bad())
        }
    }
}

/// The EXPath File functions that write: at once, as the query runs
/// (decision: writes are not held back until the query ends), and only
/// in folders opened for writing.
impl Outside {
    pub(crate) fn file_write(
        &self,
        path: &Path,
        data: FileData<'_>,
        append: bool,
    ) -> Result<(), DynamicError> {
        let encoded;
        let bytes = match data {
            FileData::Bytes(b) => b,
            FileData::Text { text, encoding } => {
                encoded = encode(text, encoding, path)?;
                &encoded
            }
        };
        self.sandbox
            .write_file(&self.access, &self.user, path, bytes, append)
            .map_err(|e| write_error(&e))
    }

    pub(crate) fn file_create_dir(&self, path: &Path) -> Result<(), DynamicError> {
        self.sandbox
            .create_dir(&self.access, &self.user, path)
            .map_err(|e| write_error(&e))
    }

    pub(crate) fn file_delete(&self, path: &Path, recursive: bool) -> Result<(), DynamicError> {
        self.sandbox
            .delete(&self.access, &self.user, path, recursive)
            .map_err(|e| write_error(&e))
    }

    pub(crate) fn file_move(&self, from: &Path, to: &Path) -> Result<(), DynamicError> {
        self.sandbox
            .rename(&self.access, &self.user, from, to)
            .map_err(|e| write_error(&e))
    }
}

/// How many bytes a reader counts besides those of a file, given its
/// size ([`Outside::read`]).
type More = fn(usize) -> usize;

/// Nothing besides the file: its bytes are what the caller holds.
fn nothing_more(_: usize) -> usize {
    0
}

/// For a file to be parsed into a tree: an estimate of the tree and of
/// what the parser holds meanwhile ([`urdr_xq_exec::parse_estimate`]),
/// and a quarter more for a file large enough to be read in parts side
/// by side, each part with a table of its own until they are joined.
fn parsing(len: usize) -> usize {
    let estimate = urdr_xq_exec::parse_estimate(len);
    if divide::threads_for(len) > 1 {
        estimate.saturating_add(estimate / 4)
    } else {
        estimate
    }
}

/// `text` in the encoding `label`.
fn encode(text: &str, label: &str, path: &Path) -> Result<Vec<u8>, DynamicError> {
    let encoding = encoding_for(label).ok_or_else(|| {
        DynamicError::file(
            "unknown-encoding",
            format!("the encoding '{label}' is not supported"),
            Span::default(),
        )
    })?;
    // encoding_rs writes UTF-16 as UTF-8, as the web does.
    if encoding == encoding_rs::UTF_16BE {
        return Ok(text.encode_utf16().flat_map(u16::to_be_bytes).collect());
    }
    if encoding == encoding_rs::UTF_16LE {
        return Ok(text.encode_utf16().flat_map(u16::to_le_bytes).collect());
    }
    let (bytes, _, unmappable) = encoding.encode(text);
    if unmappable {
        return Err(DynamicError::file(
            "io-error",
            format!(
                "the text for {} holds characters {} cannot hold",
                path.display(),
                encoding.name()
            ),
            Span::default(),
        ));
    }
    Ok(bytes.into_owned())
}

fn write_error(e: &FileError) -> DynamicError {
    let code = match e {
        FileError::NotFound(_) => "not-found",
        FileError::NoDir(_) => "no-dir",
        FileError::IsDir(_) => "is-dir",
        FileError::Exists(_) => "exists",
        FileError::Denied(_) | FileError::Io(_) => "io-error",
    };
    DynamicError::file(code, e.to_string(), Span::default())
}

/// A character XML 1.0 can hold.
fn xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{FFFE}' && c != '\u{FFFF}')
}

fn file_entry(e: urdr_security::sandbox::Entry) -> FileEntry {
    FileEntry {
        name: e.name,
        folder: e.folder,
        file: e.file,
        link: e.link,
        size: e.size,
        modified: e.modified,
    }
}

/// `file:no-dir` for a path that is not a folder, `file:io-error` for
/// one the user or the server does not open.
fn file_error(e: &AccessError) -> DynamicError {
    let (code, message) = match e {
        AccessError::NotFound(m) => ("no-dir", m.clone()),
        other => ("io-error", other.to_string()),
    };
    DynamicError::file(code, message, Span::default())
}

fn error(code: &'static str, message: String) -> DynamicError {
    DynamicError::w3c(code, message, Span::default())
}

fn limit(message: String) -> DynamicError {
    DynamicError::urdr("LIMT0001", message, Span::default())
}

fn text_error(f: Failure) -> DynamicError {
    match f {
        Failure::BadUri(why) | Failure::Unreadable(why) => error("FOUT1170", why),
        Failure::TooLarge(why) => limit(why),
        Failure::Total(e) => e,
    }
}

/// The encoding a label names. `UTF-16` without a byte order mark is big
/// endian (RFC 2781), where the WHATWG labels read it as little endian.
fn encoding_for(label: &str) -> Option<&'static encoding_rs::Encoding> {
    let label = label.trim();
    if label.eq_ignore_ascii_case("utf-16") {
        return Some(encoding_rs::UTF_16BE);
    }
    encoding_rs::Encoding::for_label(label.as_bytes())
}

/// Decodes text: a byte order mark wins, then `named`, then UTF-8. `None`
/// if the bytes do not decode.
fn decode(bytes: &[u8], named: Option<&'static encoding_rs::Encoding>) -> Option<String> {
    let (encoding, skip) =
        encoding_rs::Encoding::for_bom(bytes).unwrap_or((named.unwrap_or(encoding_rs::UTF_8), 0));
    let (text, had_errors) = encoding.decode_without_bom_handling(&bytes[skip..]);
    (!had_errors).then(|| text.into_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;

    #[test]
    fn decoding() {
        assert_eq!(decode(b"\xEF\xBB\xBFa", None).unwrap(), "a");
        assert_eq!(decode(b"\xFF\xFEa\0", None).unwrap(), "a");
        assert_eq!(decode(b"\0a", encoding_for("UTF-16")).unwrap(), "a");
        assert_eq!(decode(b"\xE9", encoding_for("iso-8859-1")).unwrap(), "é");
        assert!(decode(b"\xE9", None).is_none());
        assert!(encoding_for("klingon").is_none());
    }
}
