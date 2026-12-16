//! (unlace) The parts of a `.sla` that a load decodes on first use.
//!
//! A symbol table is mostly its subtables: x86-64's 9,121 constructors, their
//! p-code templates and the decision trees that pick among them are 80% of the
//! inflated stream, and one run resolves a few dozen constructors. A lazy load
//! keeps the inflated stream ([`SlaSource`]) and walks the subtable bodies once
//! with the flat [`Scan`] cursor, recording where each constructor and each
//! decision tree lies ([`Layout`]), instead of decoding them. The regular
//! decoders then run over those byte ranges the first time something is read:
//! a constructor when it is resolved, printed or built
//! ([`LazySubtable::constructor`]), its templates when the p-code builder needs
//! them ([`SlaSource::template`]), a decision node when a resolution walks
//! through it ([`LazyDecision`]). Every decode is the eager one over the same
//! bytes, so the values are those an eager load makes; a corrupt element is
//! reported at its first use instead of at load. The non-subtable symbols are
//! decoded at load as before.
//!
//! The walk itself is a fifth of what is left of a load, so the `.sla` cache's
//! uncompressed copy carries its result: [`index_raw_image`] appends the
//! encoded [`Layout`] and a trailer to the copy when the cache writes it, and
//! [`SlaStream::inflate`] reads the layout back instead of walking. The layout
//! lives in the same file as the stream it describes, written in one rename,
//! and names the stream's length; a copy without one, a Ghidra-built `.sla`,
//! or a compressed image is walked.
//!
//! Constructor bodies and decision trees carry no address-space attributes, so
//! they decode against an empty manager; templates decode against the engine's
//! manager, whose spaces keep the indices the `.sla` gave them.
//! `UNLACE_SLA_LAZY=0` decodes everything at load, as the XML path does.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_base::marshal::{Decoder, PackedDecode};
use unlace_base::space::{AddrSpace, AddrSpaceManager};
use unlace_num::opcodes::OpcodeDecoder;

use crate::semantics::ConstructTpl;
use crate::slaformat as sla;
use crate::slascan::{Record, Scan};
use crate::slghpatexpress::OperandValueResolver;
use crate::slghpattern::DisjointPattern;
use crate::slghsymbol::{
    ConstructTplHandle, Constructor, DecisionNode, SleighBaseTrans, SymbolWalker,
};

/// The environment switch: `0` decodes the whole `.sla` at load.
pub const LAZY_ENV: &str = "UNLACE_SLA_LAZY";

/// Is lazy decoding on (`$UNLACE_SLA_LAZY` is not `0`)?
pub fn lazy_enabled() -> bool {
    std::env::var_os(LAZY_ENV).is_none_or(|v| v != "0")
}

/// The trailer that ends an uncompressed image carrying a layout: `slx`, the
/// layout encoding's version, then the stream's and the layout's lengths as
/// little-endian `u64`s.
const LAYOUT_TRAILER: [u8; 4] = *b"slx\x01";
const TRAILER_LEN: usize = LAYOUT_TRAILER.len() + 16;

/// The parts of an uncompressed image ([`sla::RAW_SLA_HEADER`] and the packed
/// stream, optionally followed by an encoded [`Layout`] and its trailer): the
/// stream, and the layout when the trailer names it. `None` for any other
/// image.
pub fn split_raw_image(image: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let body = image.strip_prefix(&sla::RAW_SLA_HEADER)?;
    let Some(lengths) = body
        .strip_suffix(&LAYOUT_TRAILER)
        .and_then(|rest| rest.get(rest.len().checked_sub(16)?..))
    else {
        return Some((body, None));
    };
    let stream_len = u64::from_le_bytes(lengths[..8].try_into().expect("8 bytes")) as usize; // u64 -> usize: byte count
    let layout_len = u64::from_le_bytes(lengths[8..].try_into().expect("8 bytes")) as usize; // u64 -> usize: byte count
    if stream_len.checked_add(layout_len)? != body.len() - TRAILER_LEN {
        return Some((body, None));
    }
    Some((
        &body[..stream_len],
        Some(&body[stream_len..stream_len + layout_len]),
    ))
}

/// Append the encoded [`Layout`] of the uncompressed image `image` (header and
/// stream, nothing else) and the trailer that names it, after walking the
/// stream once; an image already carrying a layout is left as it is.
pub fn index_raw_image(image: &mut Vec<u8>) -> UnlaceResult<()> {
    let (stream, layout) =
        split_raw_image(image).ok_or_else(|| UnlaceError::lowlevel("Missing SLA format header"))?;
    if layout.is_some() {
        return Ok(());
    }
    let stream_len = stream.len();
    let encoded = Layout::walk(stream)?.encode();
    image.extend_from_slice(&encoded);
    image.extend_from_slice(&(stream_len as u64).to_le_bytes()); // usize -> u64: byte count
    image.extend_from_slice(&(encoded.len() as u64).to_le_bytes()); // usize -> u64: byte count
    image.extend_from_slice(&LAYOUT_TRAILER);
    Ok(())
}

/// Where the pieces of a stream's symbol table lie: what the load walk records,
/// and what the `.sla` cache's copy carries so the walk can be skipped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Layout {
    /// Where the symbol headers start (after the `<symbol_table>` scopes).
    headers_start: usize,
    /// Where the symbol contents start (after the symbol headers).
    content_start: usize,
    /// The number of `<construct_tpl>` elements: the template handle space.
    templates: usize,
    /// The runs of content elements decoded at load, in stream order.
    rest: Vec<Span>,
    /// Each `<operand_sym>`, with its symbol id.
    operands: Vec<(u32, Span)>,
    subtables: Vec<SubtableLayout>,
}

impl Layout {
    /// Refuse a layout (from a corrupt cache copy) whose counts or runs the stream cannot back,
    /// before anything is allocated from them: every template is at least one byte, and every
    /// run lies inside the stream.
    fn check(&self, stream_len: usize) -> UnlaceResult<()> {
        let corrupt = || UnlaceError::decoder("Corrupt .sla layout");
        if self.templates > stream_len {
            return Err(corrupt());
        }
        if self
            .rest
            .iter()
            .any(|run| run.start > run.end || run.end > stream_len)
        {
            return Err(corrupt());
        }
        // The runs of a real layout are disjoint, so together they fit in the stream.
        let total = self
            .rest
            .iter()
            .try_fold(0usize, |sum, run| sum.checked_add(run.end - run.start));
        if total.is_none_or(|total| total > stream_len) {
            return Err(corrupt());
        }
        Ok(())
    }
}

/// A byte range of the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// One `<subtable_sym>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SubtableLayout {
    id: u32,
    /// Whether any constructor has a `<commit>` child (a SLEIGH `globalset`).
    has_commits: bool,
    constructors: Vec<ConstructorLayout>,
    tree: Option<DecisionLayout>,
}

/// One `<constructor>`: its range and the handle of its first template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConstructorLayout {
    span: Span,
    first_template: ConstructTplHandle,
}

/// One `<decision>` as the walk leaves it: an inner node's field and its
/// children's ranges, a terminal node just its range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecisionLayout {
    span: Span,
    inner: Option<InnerLayout>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InnerLayout {
    contextdecision: bool,
    startbit: i32,
    bitsize: i32,
    children: Vec<Span>,
}

impl Layout {
    /// Walk a `<sleigh>` stream.
    fn walk(bytes: &[u8]) -> UnlaceResult<Layout> {
        let mut scan = Scan::new(bytes, 0);
        scan.open_id(sla::ELEM_SLEIGH.get_id())?;
        scan.skip_attributes()?;
        loop {
            match scan.peek()? {
                Record::Start(id) if id == sla::ELEM_SYMBOL_TABLE => break,
                Record::Start(_) => scan.skip_element()?,
                _ => return Err(UnlaceError::decoder("Missing symbol table")),
            }
        }
        scan.open()?;
        let mut scopes: i64 = 0;
        let mut symbols: i64 = 0;
        while let Some((id, value)) = scan.attribute()? {
            if id == sla::ATTRIB_SCOPESIZE {
                scopes = value.signed()?;
            } else if id == sla::ATTRIB_SYMBOLSIZE {
                symbols = value.signed()?;
            }
        }
        if scopes < 0 || symbols < 0 {
            return Err(UnlaceError::sleigh("Bad symbol table size"));
        }
        for _ in 0..scopes {
            scan.skip_element()?;
        }
        let headers_start = scan.pos();
        for _ in 0..symbols {
            scan.skip_element()?;
        }
        let mut layout = Layout {
            headers_start,
            content_start: scan.pos(),
            ..Layout::default()
        };
        loop {
            match scan.peek()? {
                Record::Start(id) if id == sla::ELEM_SUBTABLE_SYM => {
                    let subtable = scan_subtable(&mut scan, &mut layout.templates)?;
                    layout.subtables.push(subtable);
                }
                Record::Start(id) if id == sla::ELEM_OPERAND_SYM => {
                    let start = scan.pos();
                    let id = scan_symbol_id(&mut scan)?;
                    layout.operands.push((
                        id,
                        Span {
                            start,
                            end: scan.pos(),
                        },
                    ));
                }
                Record::Start(_) => {
                    let start = scan.pos();
                    scan.skip_element()?;
                    match layout.rest.last_mut() {
                        Some(run) if run.end == start => run.end = scan.pos(),
                        _ => layout.rest.push(Span {
                            start,
                            end: scan.pos(),
                        }),
                    }
                }
                Record::End(_) => break,
                Record::Attribute(_) => return Err(UnlaceError::decoder("Corrupt stream")),
            }
        }
        Ok(layout)
    }

    /// The layout as bytes (unsigned LEB128 integers; see [`Self::decode`]).
    fn encode(&self) -> Vec<u8> {
        fn put(out: &mut Vec<u8>, mut v: u64) {
            while v >= 0x80 {
                out.push((v as u8) | 0x80); // low 7 bits
                v >>= 7;
            }
            out.push(v as u8); // the last 7 bits
        }
        fn put_span(out: &mut Vec<u8>, span: Span) {
            put(out, span.start as u64); // usize -> u64: byte offset
            put(out, span.end as u64);
        }
        let mut out = Vec::new();
        put(&mut out, self.headers_start as u64);
        put(&mut out, self.content_start as u64);
        put(&mut out, self.templates as u64);
        put(&mut out, self.rest.len() as u64);
        for run in &self.rest {
            put_span(&mut out, *run);
        }
        put(&mut out, self.operands.len() as u64);
        for (id, span) in &self.operands {
            put(&mut out, u64::from(*id));
            put_span(&mut out, *span);
        }
        put(&mut out, self.subtables.len() as u64);
        for sub in &self.subtables {
            put(&mut out, u64::from(sub.id));
            put(&mut out, u64::from(sub.has_commits));
            put(&mut out, sub.constructors.len() as u64);
            for ct in &sub.constructors {
                put_span(&mut out, ct.span);
                put(&mut out, ct.first_template as u64);
            }
            match &sub.tree {
                None => put(&mut out, 0),
                Some(tree) => {
                    put(&mut out, 1);
                    put_span(&mut out, tree.span);
                    match &tree.inner {
                        None => put(&mut out, 0),
                        Some(inner) => {
                            put(&mut out, 1);
                            put(&mut out, u64::from(inner.contextdecision));
                            put(&mut out, inner.startbit as u32 as u64); // i32 bits, reinterpreted
                            put(&mut out, inner.bitsize as u32 as u64);
                            put(&mut out, inner.children.len() as u64);
                            for child in &inner.children {
                                put_span(&mut out, *child);
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// A layout from [`Self::encode`]'s bytes. Only the shape is checked here;
    /// every offset is bounds-checked by the scans and decoders that use it.
    fn decode(bytes: &[u8]) -> UnlaceResult<Layout> {
        Layout::read(bytes).ok_or_else(|| UnlaceError::decoder("Corrupt .sla layout"))
    }

    /// [`Self::decode`] with `None` for every way the bytes can be wrong (one
    /// error at the top keeps the integer reads cheap).
    fn read(bytes: &[u8]) -> Option<Layout> {
        struct Reader<'a>(&'a [u8]);
        impl Reader<'_> {
            fn get(&mut self) -> Option<u64> {
                let bytes = self.0;
                let mut v: u64 = 0;
                let mut i = 0;
                loop {
                    let b = *bytes.get(i)?;
                    if i == 9 && b > 1 {
                        return None;
                    }
                    v |= u64::from(b & 0x7f) << (7 * i);
                    i += 1;
                    if b & 0x80 == 0 {
                        self.0 = &bytes[i..];
                        return Some(v);
                    }
                }
            }
            fn size(&mut self) -> Option<usize> {
                usize::try_from(self.get()?).ok()
            }
            fn span(&mut self) -> Option<Span> {
                Some(Span {
                    start: self.size()?,
                    end: self.size()?,
                })
            }
            fn flag(&mut self) -> Option<bool> {
                match self.get()? {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                }
            }
            /// A count of items that take at least one byte each.
            fn count(&mut self) -> Option<usize> {
                let n = self.size()?;
                (n <= self.0.len()).then_some(n)
            }
        }
        let mut r = Reader(bytes);
        let mut layout = Layout {
            headers_start: r.size()?,
            content_start: r.size()?,
            templates: r.size()?,
            ..Layout::default()
        };
        let runs = r.count()?;
        layout.rest.reserve_exact(runs);
        for _ in 0..runs {
            let run = r.span()?;
            layout.rest.push(run);
        }
        let operands = r.count()?;
        layout.operands.reserve_exact(operands);
        for _ in 0..operands {
            let id = r.get()? as u32; // symbol id, C++ uintm
            layout.operands.push((id, r.span()?));
        }
        let subtables = r.count()?;
        layout.subtables.reserve_exact(subtables);
        for _ in 0..subtables {
            let id = r.get()? as u32; // symbol id, C++ uintm
            let has_commits = r.flag()?;
            let count = r.count()?;
            let mut constructors = Vec::with_capacity(count);
            for _ in 0..count {
                constructors.push(ConstructorLayout {
                    span: r.span()?,
                    first_template: r.size()?,
                });
            }
            let tree = if r.flag()? {
                let span = r.span()?;
                let inner = if r.flag()? {
                    let contextdecision = r.flag()?;
                    let startbit = r.get()? as u32 as i32; // the i32 bits put by encode
                    let bitsize = r.get()? as u32 as i32;
                    let mut children = Vec::new();
                    for _ in 0..r.count()? {
                        children.push(r.span()?);
                    }
                    Some(InnerLayout {
                        contextdecision,
                        startbit,
                        bitsize,
                        children,
                    })
                } else {
                    None
                };
                Some(DecisionLayout { span, inner })
            } else {
                None
            };
            layout.subtables.push(SubtableLayout {
                id,
                has_commits,
                constructors,
                tree,
            });
        }
        r.0.is_empty().then_some(layout)
    }
}

/// The inflated `.sla` stream and its [`Layout`]: everything before
/// `content_start` (header, spaces, scopes, symbol headers) is decoded at load
/// through a regular decoder; the contents become lazy subtables and a stream
/// of the other symbols in [`Self::scan_contents`].
pub struct SlaStream {
    bytes: Vec<u8>,
    layout: Layout,
}

impl SlaStream {
    /// The stream of a `.sla` image: a compressed one inflated and walked, or
    /// the `.sla` cache's uncompressed copy as it is, with the layout it
    /// carries ([`index_raw_image`]) or walked when it carries none.
    pub fn inflate(sla_bytes: &[u8]) -> UnlaceResult<SlaStream> {
        match split_raw_image(sla_bytes) {
            Some((stream, Some(layout))) => Ok(SlaStream {
                bytes: stream.to_vec(),
                layout: Layout::decode(layout)?,
            }),
            Some((stream, None)) => SlaStream::new(stream.to_vec()),
            None => SlaStream::new(sla::inflate_sla(sla_bytes)?),
        }
    }

    /// Walk an inflated `<sleigh>` stream.
    pub fn new(bytes: Vec<u8>) -> UnlaceResult<SlaStream> {
        let layout = Layout::walk(&bytes)?;
        Ok(SlaStream { bytes, layout })
    }

    #[cfg(test)]
    pub(crate) fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Hand the stream up to the symbol headers to `decoder`.
    pub fn ingest_prefix(&self, decoder: &mut dyn Decoder) -> UnlaceResult<()> {
        let prefix = self
            .bytes
            .get(..self.layout.headers_start)
            .ok_or_else(|| UnlaceError::decoder("Corrupt .sla layout"))?;
        decoder.ingest_stream(prefix)
    }

    /// The symbol header elements (empty when the layout is corrupt; the
    /// header count check catches that).
    pub fn headers(&self) -> &[u8] {
        self.bytes
            .get(self.layout.headers_start..self.layout.content_start)
            .unwrap_or_default()
    }

    /// The symbol contents: each `<subtable_sym>` becomes a [`LazySubtable`]
    /// and each `<operand_sym>` the range to decode it from later (both with
    /// their symbol ids), and the other elements are copied, in order, into
    /// one stream to decode now.
    #[allow(clippy::type_complexity)]
    pub(crate) fn scan_contents(
        self,
        const_space: Rc<AddrSpace>,
    ) -> UnlaceResult<(
        Rc<SlaSource>,
        Vec<(u32, LazySubtable)>,
        Vec<(u32, Span)>,
        Vec<u8>,
    )> {
        let SlaStream { bytes, layout } = self;
        layout.check(bytes.len())?;
        let rest_len = layout
            .rest
            .iter()
            .map(|run| run.end.saturating_sub(run.start))
            .sum();
        let mut rest: Vec<u8> = Vec::with_capacity(rest_len);
        for run in &layout.rest {
            let bytes = bytes
                .get(run.start..run.end)
                .ok_or_else(|| UnlaceError::decoder("Corrupt .sla layout"))?;
            rest.extend_from_slice(bytes);
        }
        let source = Rc::new(SlaSource {
            bytes,
            templates: (0..layout.templates)
                .map(|_| TemplateSlot::default())
                .collect(),
            subtable_sizes: layout
                .subtables
                .iter()
                .map(|sub| (sub.id, sub.constructors.len() as i32)) // size_t -> int4 as in C++
                .collect(),
            const_space,
            no_spaces: AddrSpaceManager::new(),
        });
        let subtables = layout
            .subtables
            .into_iter()
            .map(|sub| {
                let lazy = LazySubtable {
                    source: Rc::clone(&source),
                    id: sub.id,
                    constructors: sub
                        .constructors
                        .into_iter()
                        .map(|ct| LazyConstructor {
                            start: ct.span.start,
                            end: ct.span.end,
                            first_template: ct.first_template,
                            ct: OnceCell::new(),
                        })
                        .collect(),
                    tree: sub.tree.map(LazyDecision::from),
                    has_commits: sub.has_commits,
                };
                (sub.id, lazy)
            })
            .collect();
        Ok((source, subtables, layout.operands, rest))
    }
}

/// What every lazily decoded piece of one `.sla` shares: the inflated stream,
/// the constructor-template handle space, and the constructor count of every
/// subtable (for validating `OperandValue`s before their table is decoded).
pub struct SlaSource {
    bytes: Vec<u8>,
    templates: Vec<TemplateSlot>,
    subtable_sizes: BTreeMap<u32, i32>,
    const_space: Rc<AddrSpace>,
    /// The manager constructor bodies and decision trees decode against: they
    /// contain no address-space attributes, so it stays empty.
    no_spaces: AddrSpaceManager,
}

impl fmt::Debug for SlaSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlaSource")
            .field("bytes", &self.bytes.len())
            .field("templates", &self.templates.len())
            .field("subtable_sizes", &self.subtable_sizes)
            .finish()
    }
}

impl SlaSource {
    /// Number of constructor templates (the handle space).
    pub fn num_templates(&self) -> usize {
        self.templates.len()
    }

    /// A decoder over `span` of the stream against the empty manager (for a
    /// constructor, a decision node or an operand symbol: none of them
    /// carries an address-space attribute).
    pub(crate) fn decoder(&self, span: Span) -> UnlaceResult<PackedDecode<'_>> {
        let bytes = self
            .bytes
            .get(span.start..span.end)
            .ok_or_else(|| UnlaceError::decoder("Corrupt .sla layout"))?;
        let mut decoder = PackedDecode::new(&self.no_spaces);
        decoder.ingest_stream(bytes)?;
        Ok(decoder)
    }

    fn slot(&self, handle: ConstructTplHandle) -> UnlaceResult<&KeptTemplate> {
        self.templates
            .get(handle)
            .and_then(|slot| slot.0.get())
            .ok_or_else(|| UnlaceError::sleigh("bad ConstructTpl handle"))
    }

    /// The template behind `handle`, decoded now if this is its first use.
    pub fn template(
        &self,
        handle: ConstructTplHandle,
        manager: &AddrSpaceManager,
    ) -> UnlaceResult<&ConstructTpl> {
        let kept = self.slot(handle)?;
        if let Some(tpl) = kept.tpl.get() {
            return Ok(tpl);
        }
        let mut decoder = PackedDecode::new(manager);
        decoder.ingest_stream(&kept.bytes)?;
        let mut tpl = ConstructTpl::new();
        tpl.decode(&mut decoder)?;
        Ok(kept.tpl.get_or_init(|| tpl))
    }

    /// The delay-slot count of a template, without decoding it.
    pub fn template_delay_slot(&self, handle: ConstructTplHandle) -> UnlaceResult<u32> {
        Ok(self.slot(handle)?.delayslot)
    }

    /// Every template, decoded, in handle order (the encoder needs them all;
    /// every constructor must have been decoded first).
    pub fn all_templates(&self, manager: &AddrSpaceManager) -> UnlaceResult<Vec<ConstructTpl>> {
        (0..self.templates.len())
            .map(|handle| self.template(handle, manager).cloned())
            .collect()
    }
}

/// A constructor template's handle slot: empty until its constructor is decoded.
#[derive(Debug, Default)]
struct TemplateSlot(OnceCell<KeptTemplate>);

/// One template's encoded bytes, its `delay` attribute, and the template once
/// decoded.
#[derive(Debug)]
struct KeptTemplate {
    bytes: Vec<u8>,
    delayslot: u32,
    tpl: OnceCell<ConstructTpl>,
}

/// The `section` and `delay` attributes of one encoded `<construct_tpl>`, read
/// as `ConstructTpl::decode` reads them (section -1 and delay 0 when absent).
fn template_header(bytes: &[u8]) -> UnlaceResult<(i32, u32)> {
    let mut scan = Scan::new(bytes, 0);
    scan.open_id(sla::ELEM_CONSTRUCT_TPL.get_id())?;
    let mut sectionid: i32 = -1;
    let mut delayslot: u32 = 0;
    while let Some((id, value)) = scan.attribute()? {
        if id == sla::ATTRIB_DELAY {
            delayslot = value.signed()? as u32; // C++ intb -> uint4
        } else if id == sla::ATTRIB_SECTION {
            sectionid = value.signed()? as i32; // C++ intb -> int4
        }
    }
    Ok((sectionid, delayslot))
}

/// Open the symbol-content element at the cursor, read its `id` attribute,
/// and skip the rest of it.
fn scan_symbol_id(scan: &mut Scan<'_>) -> UnlaceResult<u32> {
    let mut element = scan.clone();
    element.open()?;
    let mut id: Option<u32> = None;
    while let Some((attrib, value)) = element.attribute()? {
        if attrib == sla::ATTRIB_ID {
            id = Some(value.unsigned()? as u32); // C++ implicit uintb -> uintm
        }
    }
    scan.skip_element()?;
    id.ok_or_else(|| UnlaceError::decoder("Attribute missing: id"))
}

/// Walk one `<subtable_sym>` element: its id, every constructor's byte range
/// and template count, and the decision tree's root. (`numct` is not read:
/// the eager decode only reserves with it, and counts what it decodes.)
fn scan_subtable(scan: &mut Scan<'_>, templates: &mut usize) -> UnlaceResult<SubtableLayout> {
    scan.open()?;
    let mut id: Option<u32> = None;
    while let Some((attrib, value)) = scan.attribute()? {
        if attrib == sla::ATTRIB_ID {
            id = Some(value.unsigned()? as u32); // C++ implicit uintb -> uintm
        }
    }
    let mut layout = SubtableLayout {
        id: id.ok_or_else(|| UnlaceError::decoder("Attribute missing: id"))?,
        has_commits: false,
        constructors: Vec::new(),
        tree: None,
    };
    loop {
        match scan.peek()? {
            Record::Start(el) if el == sla::ELEM_CONSTRUCTOR => {
                let start = scan.pos();
                let first_template = *templates;
                scan.skip_element_with(|child| {
                    if child == sla::ELEM_CONSTRUCT_TPL {
                        *templates += 1;
                    } else if child == sla::ELEM_COMMIT {
                        layout.has_commits = true;
                    }
                })?;
                layout.constructors.push(ConstructorLayout {
                    span: Span {
                        start,
                        end: scan.pos(),
                    },
                    first_template,
                });
            }
            Record::Start(el) if el == sla::ELEM_DECISION => {
                layout.tree = Some(scan_decision(scan)?);
            }
            Record::Start(_) => scan.skip_element()?,
            Record::End(_) => break,
            Record::Attribute(_) => return Err(UnlaceError::decoder("Corrupt stream")),
        }
    }
    scan.close()?;
    Ok(layout)
}

/// Walk the `<decision>` at the cursor. An inner node's children become
/// pending nodes right away (the walk passes over them anyway); a terminal
/// node is left for `DecisionNode::decode` at its first visit.
fn scan_decision(scan: &mut Scan<'_>) -> UnlaceResult<DecisionLayout> {
    let start = scan.pos();
    scan.open_id(sla::ELEM_DECISION.get_id())?;
    let mut contextdecision = false;
    let mut startbit: i32 = 0;
    let mut bitsize: i32 = 0;
    while let Some((id, value)) = scan.attribute()? {
        if id == sla::ATTRIB_CONTEXT {
            contextdecision = value.boolean()?;
        } else if id == sla::ATTRIB_STARTBIT {
            startbit = value.signed()? as i32; // C++ implicit intb -> int4
        } else if id == sla::ATTRIB_SIZE {
            bitsize = value.signed()? as i32; // C++ implicit intb -> int4
        }
    }
    let mut children = Vec::new();
    loop {
        match scan.peek()? {
            Record::Start(el) => {
                let child_start = scan.pos();
                scan.skip_element()?;
                if bitsize != 0 && el == sla::ELEM_DECISION {
                    children.push(Span {
                        start: child_start,
                        end: scan.pos(),
                    });
                }
            }
            Record::End(_) => break,
            Record::Attribute(_) => return Err(UnlaceError::decoder("Corrupt stream")),
        }
    }
    scan.close()?;
    Ok(DecisionLayout {
        span: Span {
            start,
            end: scan.pos(),
        },
        inner: (bitsize != 0).then_some(InnerLayout {
            contextdecision,
            startbit,
            bitsize,
            children,
        }),
    })
}

/// A subtable kept as its `.sla` bytes: constructors and decision nodes are
/// decoded the first time they are read.
#[derive(Debug, Clone)]
pub struct LazySubtable {
    source: Rc<SlaSource>,
    /// This subtable's symbol id.
    id: u32,
    constructors: Vec<LazyConstructor>,
    tree: Option<LazyDecision>,
    /// Whether any constructor carries a `<commit>` (a SLEIGH `globalset`).
    has_commits: bool,
}

/// A constructor's byte range, its first template handle, and the constructor
/// once decoded.
#[derive(Debug, Clone)]
struct LazyConstructor {
    start: usize,
    end: usize,
    first_template: ConstructTplHandle,
    ct: OnceCell<Constructor>,
}

impl LazySubtable {
    /// C++ `SubtableSymbol::getNumConstructors` (`size_t` as `int4`).
    pub fn num_constructors(&self) -> i32 {
        self.constructors.len() as i32
    }

    /// Does any constructor commit context (`ContextChange::Commit`)?
    pub fn has_commits(&self) -> bool {
        self.has_commits
    }

    /// C++ `SubtableSymbol::getConstructor(uintm id)`, decoding it on first use.
    pub fn constructor(&self, id: u32) -> UnlaceResult<&Constructor> {
        let lazy = self.constructors.get(id as usize).ok_or_else(|| {
            UnlaceError::sleigh("constructor id out of range (C++ indexes unchecked)")
        })?;
        if let Some(ct) = lazy.ct.get() {
            return Ok(ct);
        }
        let mut decoder = self.source.decoder(Span {
            start: lazy.start,
            end: lazy.end,
        })?;
        // C++ addConstructor(ct) BEFORE ct->decode: the table's live count
        // during this constructor's decode includes it.
        let resolver = SizeResolver {
            sizes: &self.source.subtable_sizes,
            current: (self.id, id as i32 + 1),
        };
        let mut sink = TemplateSink {
            source: &self.source,
            next: lazy.first_template,
        };
        let mut ct = Constructor::decode(&mut decoder, &resolver, &mut sink)?;
        ct.set_id(id); // C++ setId(construct.size())
        Ok(lazy.ct.get_or_init(|| ct))
    }

    /// Every constructor, decoded, in id order.
    pub fn constructors(&self) -> UnlaceResult<Vec<&Constructor>> {
        (0..self.constructors.len())
            .map(|id| self.constructor(id as u32)) // usize -> uintm constructor id
            .collect()
    }

    /// C++ `SubtableSymbol::resolve` through the lazy decision tree.
    pub fn resolve_matched(
        &self,
        walker: &(impl SymbolWalker + ?Sized),
    ) -> UnlaceResult<&(DisjointPattern, u32)> {
        let tree = self
            .tree
            .as_ref()
            .ok_or_else(|| UnlaceError::sleigh("subtable has no decision tree (not decoded)"))?;
        tree.resolve_matched(walker, &self.source, self.num_constructors())
    }

    /// The whole decision tree, decoded eagerly (the encoder needs it).
    pub fn decision_tree(&self) -> UnlaceResult<Option<DecisionNode>> {
        match &self.tree {
            None => Ok(None),
            Some(tree) => {
                let mut decoder = self.source.decoder(Span {
                    start: tree.start,
                    end: tree.end,
                })?;
                Ok(Some(DecisionNode::decode(
                    &mut decoder,
                    self.num_constructors(),
                )?))
            }
        }
    }
}

/// `OperandValue` validation during a lazy constructor decode: the current
/// table reports its live count, every other its `numct`.
struct SizeResolver<'a> {
    sizes: &'a BTreeMap<u32, i32>,
    current: (u32, i32),
}

impl OperandValueResolver for SizeResolver<'_> {
    fn num_constructors(&self, table_id: u32) -> UnlaceResult<i32> {
        if table_id == self.current.0 {
            return Ok(self.current.1);
        }
        self.sizes.get(&table_id).copied().ok_or_else(|| {
            UnlaceError::sleigh(format!(
                "symbol id {table_id} is not a subtable symbol (C++ casts unchecked)"
            ))
        })
    }
}

/// The `SleighBaseTrans` of a lazy constructor decode: each `<construct_tpl>`
/// is kept as bytes in the constructor's next handle slot.
struct TemplateSink<'a> {
    source: &'a SlaSource,
    next: ConstructTplHandle,
}

impl SleighBaseTrans for TemplateSink<'_> {
    fn get_constant_space(&self) -> Rc<AddrSpace> {
        Rc::clone(&self.source.const_space)
    }

    fn decode_construct_tpl(
        &mut self,
        decoder: &mut dyn OpcodeDecoder,
    ) -> UnlaceResult<(i32, ConstructTplHandle)> {
        let mut bytes = Vec::new();
        if !decoder.skip_element_raw(&mut bytes)? {
            return Err(UnlaceError::sleigh(
                "lazy constructor decode needs a byte decoder",
            ));
        }
        let (sectionid, delayslot) = template_header(&bytes)?;
        let slot = self
            .source
            .templates
            .get(self.next)
            .ok_or_else(|| UnlaceError::sleigh("more templates than the load scan counted"))?;
        // A slot already filled (the constructor decoded before) holds these bytes.
        let _ = slot.0.set(KeptTemplate {
            bytes,
            delayslot,
            tpl: OnceCell::new(),
        });
        let handle = self.next;
        self.next += 1;
        Ok((sectionid, handle))
    }
}

/// A decision node kept as its byte range until a resolution walks through it.
#[derive(Debug, Clone)]
pub struct LazyDecision {
    start: usize,
    end: usize,
    node: OnceCell<Node>,
}

/// A visited decision node: a terminal one is decoded whole (its pattern list
/// is what resolution reads); an inner one keeps its children lazy.
#[derive(Debug, Clone)]
enum Node {
    Leaf(DecisionNode),
    Inner {
        contextdecision: bool,
        startbit: i32,
        bitsize: i32,
        children: Vec<LazyDecision>,
    },
}

impl From<DecisionLayout> for LazyDecision {
    fn from(layout: DecisionLayout) -> LazyDecision {
        let node = OnceCell::new();
        if let Some(inner) = layout.inner {
            let _ = node.set(Node::Inner {
                contextdecision: inner.contextdecision,
                startbit: inner.startbit,
                bitsize: inner.bitsize,
                children: inner
                    .children
                    .into_iter()
                    .map(|span| LazyDecision {
                        start: span.start,
                        end: span.end,
                        node: OnceCell::new(),
                    })
                    .collect(),
            });
        }
        LazyDecision {
            start: layout.span.start,
            end: layout.span.end,
            node,
        }
    }
}

impl LazyDecision {
    fn node(&self, source: &SlaSource, numct: i32) -> UnlaceResult<&Node> {
        if let Some(node) = self.node.get() {
            return Ok(node);
        }
        let scanned = LazyDecision::from(scan_decision(&mut Scan::new(&source.bytes, self.start))?);
        let node = match scanned.node.into_inner() {
            Some(inner) => inner,
            None => {
                let mut decoder = source.decoder(Span {
                    start: self.start,
                    end: self.end,
                })?;
                Node::Leaf(DecisionNode::decode(&mut decoder, numct)?)
            }
        };
        Ok(self.node.get_or_init(|| node))
    }

    /// C++ `DecisionNode::resolve`, decoding each node on the way down on its
    /// first visit.
    fn resolve_matched(
        &self,
        walker: &(impl SymbolWalker + ?Sized),
        source: &SlaSource,
        numct: i32,
    ) -> UnlaceResult<&(DisjointPattern, u32)> {
        match self.node(source, numct)? {
            Node::Leaf(node) => node.resolve_matched(walker),
            Node::Inner {
                contextdecision,
                startbit,
                bitsize,
                children,
            } => {
                let val = if *contextdecision {
                    walker.get_context_bits(*startbit, *bitsize)?
                } else {
                    walker.get_instruction_bits(*startbit, *bitsize)?
                };
                children
                    .get(val as usize)
                    .ok_or_else(|| UnlaceError::decoder("Decision node has too few children"))?
                    .resolve_matched(walker, source, numct)
            }
        }
    }
}

#[cfg(test)]
mod check_tests;
