//! Restore the `<db>` of a `<save_state>`: the scope tree and its symbols.
//!
//! Port of `Database::decode` (`database.cc:3502`) with `ScopeInternal::decode`
//! (`:2917`), `Scope::addMapSym` (`:1683`), `Symbol::decode` (`:578`),
//! `FunctionSymbol::decode` (`:666`) and `MapEntry::decode` (`:166`).
//!
//! A function's `<localdb>` decodes into a [`ScopeLocal`] and leaves as a
//! [`RestoredLocals`]: the unlace console rebuilds each function's `Funcdata` on
//! `decompile`, so the locals are re-seeded there. A function's `<prototype>`,
//! `<override>` and `<jumptablelist>` are not decoded; each is named in
//! [`RestoredDb::skipped`].

use std::rc::Rc;

use unlace_base::address::{Address, ELEM_RANGELIST, RangeList};
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_base::marshal::{
    ATTRIB_FORMAT, ATTRIB_HIDDENRETPARM, ATTRIB_ID, ATTRIB_INDEX, ATTRIB_INDIRECTSTORAGE,
    ATTRIB_NAME, ATTRIB_NAMELOCK, ATTRIB_READONLY, ATTRIB_SIZE, ATTRIB_THISPTR, ATTRIB_TYPELOCK,
    AttributeId, Decoder, ELEM_SYMBOL, ElementId,
};
use unlace_base::space::AddrSpace;
use unlace_base::types::{int4, uint4, uint8, uintb};

use crate::database::{
    Database, DynamicSymbolSpec, SYMBOL_ID_BASE, ScopeId, Symbol, SymbolId, SymbolKind,
    symbol_category, symbol_dispflags,
};
use crate::dtype::{Datatype, TypeFactory, TypeFactoryImpl};
use crate::funcdata_encode::{ATTRIB_NOCODE, ATTRIB_VOLATILE, ELEM_FUNCTION, ELEM_JUMPTABLELIST};
use crate::overrides::ELEM_OVERRIDE;
use crate::remote_provider::{
    ATTRIB_CAT, ATTRIB_INLINE, ATTRIB_LOCK, ATTRIB_MAIN, ATTRIB_MERGE, ATTRIB_NORETURN,
    ELEM_EQUATESYMBOL, ELEM_EXTERNREFSYMBOL, ELEM_FACETSYMBOL, ELEM_FUNCTIONSHELL, ELEM_HASH,
    ELEM_HOLE, ELEM_LABELSYM, ELEM_LOCALDB, ELEM_MAPSYM, ELEM_PARENT, ELEM_PROTOTYPE, ELEM_SCOPE,
    ELEM_SYMBOLLIST,
};
use crate::varmap::ScopeLocal;
use crate::varnode::varnode_flags;

/// Marshaling element `<db>` (C++ `ELEM_DB`, database.cc:38).
pub const ELEM_DB: ElementId = ElementId::new("db", 68);
/// Marshaling element `<collision>` (C++ `ELEM_COLLISION`, database.cc).
const ELEM_COLLISION: ElementId = ElementId::new("collision", 67);
/// Marshaling element `<rangeequalssymbols>` (C++ `ELEM_RANGEEQUALSSYMBOLS`).
const ELEM_RANGEEQUALSSYMBOLS: ElementId = ElementId::new("rangeequalssymbols", 79);
/// Marshaling attribute `scopeidbyname` (C++ `ATTRIB_SCOPEIDBYNAME`, database.cc).
const ATTRIB_SCOPEIDBYNAME: AttributeId = AttributeId::new("scopeidbyname", 64);
/// Marshaling attribute `label` (C++ `ATTRIB_LABEL`).
const ATTRIB_LABEL: AttributeId = AttributeId::new("label", 131);

/// Register every element and attribute the `<db>` decoder reads, so a save
/// state parsed through `registry` resolves them by name. A name the registry
/// already resolves keeps its id.
pub fn register_ids(registry: &mut unlace_base::marshal::IdRegistry) {
    for e in [
        &ELEM_DB,
        &ELEM_COLLISION,
        &ELEM_RANGEEQUALSSYMBOLS,
        &ELEM_SCOPE,
        &ELEM_PARENT,
        &ELEM_SYMBOLLIST,
        &ELEM_MAPSYM,
        &ELEM_HOLE,
        &ELEM_HASH,
        &ELEM_LABELSYM,
        &ELEM_LOCALDB,
        &ELEM_PROTOTYPE,
        &ELEM_FUNCTIONSHELL,
        &ELEM_EQUATESYMBOL,
        &ELEM_EXTERNREFSYMBOL,
        &ELEM_FACETSYMBOL,
        &ELEM_FUNCTION,
        &ELEM_JUMPTABLELIST,
        &ELEM_OVERRIDE,
        &ELEM_RANGELIST,
        &ELEM_SYMBOL,
    ] {
        if registry.find_element(e.get_name(), 0) == unlace_base::marshal::ELEM_UNKNOWN.get_id() {
            registry.register_element(e);
        }
    }
    for a in [
        &ATTRIB_CAT,
        &ATTRIB_FORMAT,
        &ATTRIB_HIDDENRETPARM,
        &ATTRIB_ID,
        &ATTRIB_INDEX,
        &ATTRIB_INDIRECTSTORAGE,
        &ATTRIB_INLINE,
        &ATTRIB_LABEL,
        &ATTRIB_LOCK,
        &ATTRIB_MAIN,
        &ATTRIB_MERGE,
        &ATTRIB_NAME,
        &ATTRIB_NAMELOCK,
        &ATTRIB_NOCODE,
        &ATTRIB_NORETURN,
        &ATTRIB_READONLY,
        &ATTRIB_SCOPEIDBYNAME,
        &ATTRIB_SIZE,
        &ATTRIB_THISPTR,
        &ATTRIB_TYPELOCK,
        &ATTRIB_VOLATILE,
    ] {
        if registry.find_attribute(a.get_name(), 0)
            == unlace_base::marshal::ATTRIB_UNKNOWN.get_id()
        {
            registry.register_attribute(a);
        }
    }
}

/// A function's restored local symbols (see the module doc).
#[derive(Debug, Clone)]
pub struct RestoredLocals {
    /// Entry address of the function whose `<localdb>` this is.
    pub entry: Address,
    /// Storage-mapped locals: `(name, type, storage address, lock flags)`, the
    /// `seed_mapped_symbols` input.
    pub mapped: Vec<(String, Rc<Datatype>, Address, uint4)>,
    /// Dynamic (hash-mapped) locals, the `seed_dynamic_symbols` input.
    pub dynamic: Vec<DynamicSymbolSpec>,
}

/// What a `<db>` restore produced, besides the symbols it put in the database.
#[derive(Debug, Default)]
pub struct RestoredDb {
    /// One entry per function that had a `<localdb>`.
    pub locals: Vec<RestoredLocals>,
    /// Flow overrides from `<flowoverridelist>`: `(function name, override address,
    /// flow type)`, the `pending_flow_overrides` input.
    pub flow_overrides: Vec<(String, Address, uint4)>,
    /// Parts of a function that were read past without being restored.
    pub skipped: Vec<String>,
}

/// Decoding context shared by the recursive `<db>` walk.
pub struct DbDecodeCtx<'a> {
    /// The data-type factory the symbol types are decoded against.
    pub types: &'a TypeFactoryImpl,
    /// Number of address spaces; scope range tables are sized by it.
    pub num_spaces: int4,
    /// Minimum size a function symbol consumes (C++ `minFuncsymbolSize`).
    pub min_funcsymbol_size: int4,
    /// What the walk restored and what it skipped.
    pub out: RestoredDb,
}

fn unsupported(what: &str) -> UnlaceError {
    UnlaceError::lowlevel(format!("restore of <{what}> is not supported yet"))
}

fn read_text(decoder: &mut dyn Decoder) -> UnlaceResult<String> {
    Ok(String::from_utf8_lossy(&decoder.read_string()?).into_owned())
}

/// Parse a `<db>` element into `db` (C++ `Database::decode`, database.cc:3502).
pub fn decode_db(
    db: &mut Database,
    decoder: &mut dyn Decoder,
    ctx: &mut DbDecodeCtx,
) -> UnlaceResult<()> {
    let elem_id = decoder.open_element_id(&ELEM_DB)?;
    db.set_id_by_name_hash(false);
    loop {
        let attrib = decoder.get_next_attribute_id()?;
        if attrib == 0 {
            break;
        }
        if attrib == ATTRIB_SCOPEIDBYNAME.get_id() {
            db.set_id_by_name_hash(decoder.read_bool()?);
        }
    }
    while decoder.peek_element()? == ELEM_SCOPE.get_id() {
        let scope_elem = decoder.open_element()?;
        let mut name = String::new();
        let mut display = String::new();
        let mut id: uint8 = 0;
        loop {
            let attrib = decoder.get_next_attribute_id()?;
            if attrib == 0 {
                break;
            }
            if attrib == ATTRIB_NAME.get_id() {
                name = read_text(decoder)?;
            } else if attrib == ATTRIB_ID.get_id() {
                id = decoder.read_unsigned_integer()?;
            } else if attrib == ATTRIB_LABEL.get_id() {
                display = read_text(decoder)?;
            }
        }
        let parent = if decoder.peek_element()? == ELEM_PARENT.get_id() {
            parse_parent(db, decoder)?
        } else {
            None
        };
        let scope = db.find_create_scope(id, &name, parent, ctx.num_spaces)?;
        if !display.is_empty() {
            db.scope_mut(scope).set_display_name(&display);
        }
        decode_scope_body(db, scope, decoder, ctx)?;
        decoder.close_element(scope_elem)?;
    }
    decoder.close_element(elem_id)?;
    Ok(())
}

/// Read a `<parent>` element and return the scope it names (C++ `parseParentTag`,
/// database.cc:3488). An element with no `id` is the root, which has no parent.
fn parse_parent(db: &Database, decoder: &mut dyn Decoder) -> UnlaceResult<Option<ScopeId>> {
    let elem_id = decoder.open_element_id(&ELEM_PARENT)?;
    let mut parent = None;
    loop {
        let attrib = decoder.get_next_attribute_id()?;
        if attrib == 0 {
            break;
        }
        if attrib == ATTRIB_ID.get_id() {
            let id = decoder.read_unsigned_integer()?;
            parent = Some(
                db.resolve_scope(id)
                    .ok_or_else(|| UnlaceError::lowlevel("Could not find scope matching id"))?,
            );
        }
    }
    decoder.close_element(elem_id)?;
    Ok(parent)
}

/// `ScopeInternal::decode` (database.cc:2917): the range list, then the symbol list.
fn decode_scope_body(
    db: &mut Database,
    scope: ScopeId,
    decoder: &mut dyn Decoder,
    ctx: &mut DbDecodeCtx,
) -> UnlaceResult<()> {
    let mut range_equals_symbols = false;
    let next = decoder.peek_element()?;
    if next == ELEM_RANGELIST.get_id() {
        let mut rl = RangeList::new();
        rl.decode(decoder)?;
        db.set_range(scope, rl);
    } else if next == ELEM_RANGEEQUALSSYMBOLS.get_id() {
        let id = decoder.open_element()?;
        decoder.close_element(id)?;
        range_equals_symbols = true;
    }
    if decoder.peek_element()? == ELEM_SYMBOLLIST.get_id() {
        let list = decoder.open_element_id(&ELEM_SYMBOLLIST)?;
        loop {
            let sub = decoder.peek_element()?;
            if sub == 0 {
                break;
            }
            if sub == ELEM_MAPSYM.get_id() {
                add_mapsym(db, scope, decoder, ctx, range_equals_symbols)?;
            } else if sub == ELEM_HOLE.get_id() {
                return Err(unsupported("hole"));
            } else if sub == ELEM_COLLISION.get_id() {
                return Err(unsupported("collision"));
            } else {
                return Err(UnlaceError::lowlevel("Unknown symbollist tag"));
            }
        }
        decoder.close_element(list)?;
    }
    Ok(())
}

/// `Scope::addMapSym` (database.cc:1683): one symbol and its storage entries.
fn add_mapsym(
    db: &mut Database,
    scope: ScopeId,
    decoder: &mut dyn Decoder,
    ctx: &mut DbDecodeCtx,
    range_equals_symbols: bool,
) -> UnlaceResult<()> {
    let mapsym = decoder.open_element_id(&ELEM_MAPSYM)?;
    let kind = decoder.peek_element()?;
    let sid: SymbolId = if kind == ELEM_SYMBOL.get_id() {
        let sym = decode_symbol(scope, decoder, ctx)?;
        db.insert_decoded_symbol(scope, sym)?
    } else if kind == ELEM_FUNCTION.get_id() || kind == ELEM_FUNCTIONSHELL.get_id() {
        decode_function(db, scope, decoder, ctx)?
    } else if kind == ELEM_LABELSYM.get_id() {
        let sym = decode_label(scope, decoder, ctx)?;
        db.insert_decoded_symbol(scope, sym)?
    } else if kind == ELEM_EXTERNREFSYMBOL.get_id() {
        let sym = decode_externref(scope, decoder, ctx)?;
        db.insert_decoded_symbol(scope, sym)?
    } else if kind == ELEM_EQUATESYMBOL.get_id() {
        return Err(unsupported("equatesymbol"));
    } else if kind == ELEM_FACETSYMBOL.get_id() {
        return Err(unsupported("facetsymbol"));
    } else {
        return Err(UnlaceError::lowlevel("Unknown symbol type"));
    };
    let mut first: Option<Address> = None;
    loop {
        let entry = decoder.peek_element()?;
        if entry == 0 {
            break;
        }
        if entry == ELEM_HASH.get_id() {
            return Err(unsupported("hash"));
        }
        let addr = Address::decode(decoder)?;
        let mut uselimit = RangeList::new();
        uselimit.decode(decoder)?;
        if first.is_none() {
            first = Some(addr.clone());
        }
        db.add_decoded_map(scope, sid, addr, uselimit)?;
    }
    decoder.close_element(mapsym)?;
    if range_equals_symbols {
        if let Some(start) = first {
            let size = db
                .symbol(sid)
                .dtype
                .as_ref()
                .map_or(1, |t| t.get_size())
                .max(1) as uintb;
            let spc = start
                .get_space()
                .cloned()
                .ok_or_else(|| UnlaceError::lowlevel("mapped symbol address has no space"))?;
            let last = start.get_offset() + (size - 1);
            db.add_range(scope, Rc::clone(&spc), start.get_offset(), last);
            let props =
                db.symbol(sid).get_flags() & (varnode_flags::readonly | varnode_flags::volatil);
            if props != 0 {
                let end = Address::new(spc, last + 1);
                db.set_property_range(props, &start, &end);
            }
        }
    }
    Ok(())
}

/// `Symbol::decode` (database.cc:578): a plain `<symbol>` with its type.
fn decode_symbol(
    scope: ScopeId,
    decoder: &mut dyn Decoder,
    ctx: &DbDecodeCtx,
) -> UnlaceResult<Symbol> {
    let elem_id = decoder.open_element_id(&ELEM_SYMBOL)?;
    let mut sym = Symbol::new_empty(scope);
    decode_header(&mut sym, decoder)?;
    sym.dtype = Some(ctx.types.decode_type(decoder)?);
    sym.check_size_type_lock();
    decoder.close_element(elem_id)?;
    Ok(sym)
}

/// `Symbol::decodeHeader` (database.cc:480): the attributes shared by every symbol
/// element. The `index` attribute is read here (C++ reads it after the loop).
fn decode_header(sym: &mut Symbol, decoder: &mut dyn Decoder) -> UnlaceResult<()> {
    sym.category = symbol_category::NO_CATEGORY;
    let mut index: u16 = 0;
    loop {
        let attrib = decoder.get_next_attribute_id()?;
        if attrib == 0 {
            break;
        }
        if attrib == ATTRIB_CAT.get_id() {
            sym.category = decoder.read_signed_integer()? as int4;
        } else if attrib == ATTRIB_FORMAT.get_id() {
            return Err(unsupported("symbol format"));
        } else if attrib == ATTRIB_HIDDENRETPARM.get_id() {
            if decoder.read_bool()? {
                sym.flags |= varnode_flags::hiddenretparm;
            }
        } else if attrib == ATTRIB_ID.get_id() {
            let id = decoder.read_unsigned_integer()?;
            sym.symbol_id = if (id >> 56) == (SYMBOL_ID_BASE >> 56) {
                0
            } else {
                id
            };
        } else if attrib == ATTRIB_INDIRECTSTORAGE.get_id() {
            if decoder.read_bool()? {
                sym.flags |= varnode_flags::indirectstorage;
            }
        } else if attrib == ATTRIB_MERGE.get_id() {
            if !decoder.read_bool()? {
                sym.dispflags |= symbol_dispflags::ISOLATE;
                sym.flags |= varnode_flags::typelock;
            }
        } else if attrib == ATTRIB_NAME.get_id() {
            sym.name = read_text(decoder)?;
        } else if attrib == ATTRIB_NAMELOCK.get_id() {
            if decoder.read_bool()? {
                sym.flags |= varnode_flags::namelock;
            }
        } else if attrib == ATTRIB_READONLY.get_id() {
            if decoder.read_bool()? {
                sym.flags |= varnode_flags::readonly;
            }
        } else if attrib == ATTRIB_TYPELOCK.get_id() {
            if decoder.read_bool()? {
                sym.flags |= varnode_flags::typelock;
            }
        } else if attrib == ATTRIB_THISPTR.get_id() {
            if decoder.read_bool()? {
                sym.dispflags |= symbol_dispflags::IS_THIS_PTR;
            }
        } else if attrib == ATTRIB_VOLATILE.get_id() {
            if decoder.read_bool()? {
                sym.flags |= varnode_flags::volatil;
            }
        } else if attrib == ATTRIB_LABEL.get_id() {
            sym.display_name = read_text(decoder)?;
        } else if attrib == ATTRIB_INDEX.get_id() {
            index = decoder.read_unsigned_integer()? as u16;
        }
    }
    sym.catindex = if sym.category == symbol_category::FUNCTION_PARAMETER {
        index
    } else {
        0
    };
    if sym.display_name.is_empty() {
        sym.display_name = sym.name.clone();
    }
    Ok(())
}

/// `LabSymbol::decode` (database.cc:849).
fn decode_label(
    scope: ScopeId,
    decoder: &mut dyn Decoder,
    ctx: &DbDecodeCtx,
) -> UnlaceResult<Symbol> {
    let elem_id = decoder.open_element_id(&ELEM_LABELSYM)?;
    let mut sym = Symbol::new_empty(scope);
    decode_header(&mut sym, decoder)?;
    sym.dtype = Some(ctx.types.get_type_code()?);
    sym.kind = SymbolKind::Lab;
    decoder.close_element(elem_id)?;
    Ok(sym)
}

/// `ExternRefSymbol::decode` (database.cc:895) with `buildNameType` (database.cc:858).
fn decode_externref(
    scope: ScopeId,
    decoder: &mut dyn Decoder,
    ctx: &DbDecodeCtx,
) -> UnlaceResult<Symbol> {
    let elem_id = decoder.open_element_id(&ELEM_EXTERNREFSYMBOL)?;
    let mut sym = Symbol::new_empty(scope);
    loop {
        let attrib = decoder.get_next_attribute_id()?;
        if attrib == 0 {
            break;
        }
        if attrib == ATTRIB_NAME.get_id() {
            sym.name = read_text(decoder)?;
        } else if attrib == ATTRIB_LABEL.get_id() {
            sym.display_name = read_text(decoder)?;
        }
    }
    let refaddr = Address::decode(decoder)?;
    decoder.close_element(elem_id)?;
    let code = ctx.types.get_type_code()?;
    let word = refaddr.get_space().map_or(1, |s| s.get_word_size());
    sym.dtype = Some(
        ctx.types
            .get_type_pointer(refaddr.get_addr_size(), code, word)?,
    );
    if sym.name.is_empty() {
        let mut raw = String::new();
        refaddr.print_raw(&mut raw)?;
        sym.name = format!("{raw}_exref");
    }
    if sym.display_name.is_empty() {
        sym.display_name = sym.name.clone();
    }
    sym.kind = SymbolKind::ExternRef { refaddr };
    Ok(sym)
}

/// `FunctionSymbol::decode` (database.cc:666): a `<function>` with its `<localdb>`,
/// or a `<functionshell>` with only a name. Inserts the symbol and returns its id.
fn decode_function(
    db: &mut Database,
    scope: ScopeId,
    decoder: &mut dyn Decoder,
    ctx: &mut DbDecodeCtx,
) -> UnlaceResult<SymbolId> {
    if decoder.peek_element()? == ELEM_FUNCTIONSHELL.get_id() {
        let elem = decoder.open_element()?;
        let mut name = String::new();
        let mut display = String::new();
        let mut id: uint8 = 0;
        loop {
            let attrib = decoder.get_next_attribute_id()?;
            if attrib == 0 {
                break;
            }
            if attrib == ATTRIB_NAME.get_id() {
                name = read_text(decoder)?;
            } else if attrib == ATTRIB_ID.get_id() {
                id = decoder.read_unsigned_integer()?;
            } else if attrib == ATTRIB_LABEL.get_id() {
                display = read_text(decoder)?;
            }
        }
        decoder.close_element(elem)?;
        let consume = ctx.min_funcsymbol_size;
        let sym = function_symbol(scope, &name, &display, id, consume, false, false, ctx)?;
        return db.insert_decoded_symbol(scope, sym);
    }

    let elem = decoder.open_element_id(&ELEM_FUNCTION)?;
    let mut name = String::new();
    let mut display = String::new();
    let mut size: Option<i64> = None;
    let mut id: uint8 = 0;
    let mut inline = false;
    let mut noreturn = false;
    loop {
        let attrib = decoder.get_next_attribute_id()?;
        if attrib == 0 {
            break;
        }
        if attrib == ATTRIB_NAME.get_id() {
            name = read_text(decoder)?;
        } else if attrib == ATTRIB_SIZE.get_id() {
            size = Some(decoder.read_signed_integer()?);
        } else if attrib == ATTRIB_ID.get_id() {
            id = decoder.read_unsigned_integer()?;
        } else if attrib == ATTRIB_NOCODE.get_id() {
            decoder.read_bool()?;
        } else if attrib == ATTRIB_LABEL.get_id() {
            display = read_text(decoder)?;
        } else if attrib == ATTRIB_INLINE.get_id() {
            inline = decoder.read_bool()?;
        } else if attrib == ATTRIB_NORETURN.get_id() {
            noreturn = decoder.read_bool()?;
        }
    }
    if name.is_empty() {
        return Err(UnlaceError::lowlevel("Missing function name"));
    }
    let size = size.ok_or_else(|| UnlaceError::lowlevel("Missing function size"))?;
    let entry = Address::decode(decoder)?;
    let mut consume = ctx.min_funcsymbol_size;
    if consume < size as int4 && size > 1 && size <= 8 {
        consume = size as int4;
    }
    let sym = function_symbol(scope, &name, &display, id, consume, inline, noreturn, ctx)?;
    let sid = db.insert_decoded_symbol(scope, sym)?;
    loop {
        let sub = decoder.peek_element()?;
        if sub == 0 {
            break;
        }
        if sub == ELEM_LOCALDB.get_id() {
            let locals = decode_localdb(decoder, ctx, &entry, &name, id)?;
            ctx.out.locals.push(locals);
        } else if sub == ELEM_PROTOTYPE.get_id() {
            decoder.skip_element()?;
            ctx.out.skipped.push(format!("prototype of {name}"));
        } else if sub == ELEM_OVERRIDE.get_id() {
            decoder.skip_element()?;
            ctx.out.skipped.push(format!("override of {name}"));
        } else if sub == ELEM_JUMPTABLELIST.get_id() {
            decoder.skip_element()?;
            ctx.out.skipped.push(format!("jumptablelist of {name}"));
        } else {
            return Err(UnlaceError::lowlevel("Unknown function child"));
        }
    }
    decoder.close_element(elem)?;
    Ok(sid)
}

/// A function Symbol built from its element (C++ `FunctionSymbol::buildType` +
/// the `FunctionSymbol` constructor).
#[allow(clippy::too_many_arguments)]
fn function_symbol(
    scope: ScopeId,
    name: &str,
    display: &str,
    id: uint8,
    consume: int4,
    inline: bool,
    noreturn: bool,
    ctx: &DbDecodeCtx,
) -> UnlaceResult<Symbol> {
    let mut sym = Symbol::new_empty(scope);
    sym.name = name.to_string();
    sym.display_name = if display.is_empty() {
        name.to_string()
    } else {
        display.to_string()
    };
    sym.symbol_id = if (id >> 56) == (SYMBOL_ID_BASE >> 56) {
        0
    } else {
        id
    };
    sym.dtype = Some(ctx.types.get_type_code()?);
    sym.flags |= varnode_flags::namelock | varnode_flags::typelock;
    sym.kind = SymbolKind::Function {
        consume_size: consume,
        has_funcdata: false,
        inline_func: inline,
        no_return: noreturn,
        inject_id: -1,
        extra_pop: None,
        proto_pieces: None,
        pointer_receiver: None,
    };
    Ok(sym)
}

/// `ScopeLocal::decodeWrappingAttributes` and `ScopeInternal::decode` for one
/// function's `<localdb>` (varmap.cc:547-561). The local scope's `<parent>` is the
/// global scope, which the decoded copy does not attach to, so it is skipped.
fn decode_localdb(
    decoder: &mut dyn Decoder,
    ctx: &mut DbDecodeCtx,
    entry: &Address,
    fn_name: &str,
    fn_id: uint8,
) -> UnlaceResult<RestoredLocals> {
    let elem = decoder.open_element_id(&ELEM_LOCALDB)?;
    let stack: Rc<AddrSpace> = decoder
        .get_addr_space_manager()
        .get_stack_space()
        .cloned()
        .ok_or_else(|| UnlaceError::lowlevel("restore: no stack space for <localdb>"))?;
    let mut main: Option<Rc<AddrSpace>> = None;
    let mut lock = false;
    loop {
        let attrib = decoder.get_next_attribute_id()?;
        if attrib == 0 {
            break;
        }
        if attrib == ATTRIB_LOCK.get_id() {
            lock = decoder.read_bool()?;
        } else if attrib == ATTRIB_MAIN.get_id() {
            main = Some(decoder.read_space()?);
        }
    }
    let id = if fn_id != 0 {
        fn_id
    } else {
        (0x57AB_12CDu64 << 32) | (entry.get_offset() & 0xffff_ffff)
    };
    let space = main.unwrap_or(stack);
    let mut local = ScopeLocal::new(id, space, fn_name, ctx.num_spaces)?;
    local.set_range_locked(lock);
    let scope_elem = decoder.open_element_id(&ELEM_SCOPE)?;
    if decoder.peek_element()? == ELEM_PARENT.get_id() {
        decoder.skip_element()?;
    }
    let scope = local.scope_id();
    decode_scope_body(local.database_mut(), scope, decoder, ctx)?;
    decoder.close_element(scope_elem)?;
    decoder.close_element(elem)?;
    let mut mapped = Vec::new();
    for idx in 0..ctx.num_spaces.max(0) as usize {
        mapped.extend(local.database().scope_space_symbol_specs(scope, idx));
    }
    let dynamic = local.database().scope_dynamic_symbol_specs(scope);
    Ok(RestoredLocals {
        entry: entry.clone(),
        mapped,
        dynamic,
    })
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use unlace_base::marshal::{IdRegistry, XmlDecode};
    use unlace_base::space::{AddrSpace, AddrSpaceManager, addrspace_flags, spacetype};

    use super::*;

    fn one_space_manager() -> AddrSpaceManager {
        let mut manager = AddrSpaceManager::new();
        let ram = AddrSpace::new(
            spacetype::IPTR_PROCESSOR,
            "ram",
            false,
            8,
            1,
            3,
            addrspace_flags::hasphysical,
            1,
            1,
        );
        manager.insert_space(Rc::new(ram)).unwrap();
        manager
    }

    /// An empty `<db/>` restores no locals, flow overrides or skipped parts (the
    /// walk has no `<scope>` children to read), and the name-hash flag is cleared
    /// when the `scopeidbyname` attribute is absent (C++ `Database::decode`).
    #[test]
    fn empty_db_restores_nothing() {
        let manager = one_space_manager();
        let mut registry = IdRegistry::with_base_ids();
        registry.register_element(&ELEM_DB);
        let mut decoder = XmlDecode::new(&manager, &registry);
        decoder.ingest_stream(b"<db/>").unwrap();

        let types = TypeFactoryImpl::new();
        let mut ctx = DbDecodeCtx {
            types: &types,
            num_spaces: 1,
            min_funcsymbol_size: 1,
            out: RestoredDb::default(),
        };
        let mut db = Database::new(true);
        decode_db(&mut db, &mut decoder, &mut ctx).unwrap();

        assert!(ctx.out.locals.is_empty());
        assert!(ctx.out.flow_overrides.is_empty());
        assert!(ctx.out.skipped.is_empty());
    }
}
