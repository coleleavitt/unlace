//! Restore the `<save_state>` of a Ghidra save file into a loaded program.
//!
//! Port of `Architecture::restoreXml` (`architecture.cc:503`) and the flow-override
//! walk of `Architecture::decodeFlowOverride` (`architecture.cc:452`). The
//! `<binaryimage>` and `<coretypes>` are applied by the bootstrap before this runs,
//! as `XmlArchitecture::restoreXml` applies them through `init` (`xml_arch.cc:116`).

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_base::marshal::{ATTRIB_TYPE, Decoder, ElementId, IdRegistry, XmlDecode};
use unlace_base::xml::Element;
use unlace_decomp::architecture::Architecture;
use unlace_decomp::overrides::{ELEM_FLOW, Override};
use unlace_decomp::pcodeinject::ELEM_INJECTDEBUG;
use unlace_decomp::unlace_savedb::{self, DbDecodeCtx, RestoredDb};
use unlace_sleigh::globalcontext::{ContextDatabase, ELEM_CONTEXT_POINTS};

/// Marshaling element `<save_state>` (C++ `ELEM_SAVE_STATE`, architecture.cc).
const ELEM_SAVE_STATE: ElementId = ElementId::new("save_state", 154);
/// Marshaling element `<flowoverridelist>` (C++ `ELEM_FLOWOVERRIDELIST`).
const ELEM_FLOWOVERRIDELIST: ElementId = ElementId::new("flowoverridelist", 140);
/// Marshaling element `<calldest>` (C++ `ELEM_CALLDEST`).
const ELEM_CALLDEST: ElementId = ElementId::new("calldest", 221);

/// Restore the children of `<save_state>` into `arch`, in document order (C++
/// `Architecture::restoreXml`). Returns what the restore produced beyond the
/// symbol database: the function locals and flow overrides for the console to
/// re-seed, and the parts that were not restored.
pub(crate) fn restore_save_state(
    arch: &mut Architecture,
    save_state: &Rc<Element>,
    registry: &IdRegistry,
) -> UnlaceResult<RestoredDb> {
    let manager = arch.manage_rc();
    let types = arch.types_rc();
    let mut decoder = XmlDecode::new_with_root(&manager, registry, save_state, 0);
    let save = decoder.open_element_id(&ELEM_SAVE_STATE)?;
    loop {
        if decoder.get_next_attribute_id()? == 0 {
            break;
        }
        decoder.read_bool()?;
    }
    let mut ctx = DbDecodeCtx {
        types: &types,
        num_spaces: manager.num_spaces(),
        min_funcsymbol_size: arch.min_funcsymbol_size,
        out: RestoredDb::default(),
    };
    loop {
        let sub = decoder.peek_element()?;
        if sub == 0 {
            break;
        }
        if sub == unlace_decomp::dtype::ELEM_TYPEGRP.get_id() {
            types.decode_typegrp(&mut decoder)?;
        } else if sub == unlace_savedb::ELEM_DB.get_id() {
            unlace_savedb::decode_db(&mut arch.symboltab, &mut decoder, &mut ctx)?;
        } else if sub == ELEM_CONTEXT_POINTS.get_id() {
            arch.with_context_db_mut(|db| db.decode(&mut decoder))?;
        } else if sub == unlace_decomp::comment::ELEM_COMMENTDB.get_id() {
            let elem = decoder.open_element()?;
            let has_comments = decoder.peek_element()? != 0;
            decoder.close_element_skipping(elem)?;
            if has_comments {
                ctx.out.skipped.push("<commentdb> comments".to_string());
            }
        } else if sub == unlace_decomp::stringmanage::ELEM_STRINGMANAGE.get_id() {
            arch.string_manager.borrow_mut().base.decode(&mut decoder)?;
        } else if sub == unlace_decomp::options::ELEM_OPTIONSLIST.get_id() {
            let mut options = std::mem::take(&mut arch.options);
            let decoded = options.decode(&mut decoder, &mut *arch);
            arch.options = options;
            decoded?;
        } else if sub == ELEM_FLOWOVERRIDELIST.get_id() {
            decode_flow_overrides(arch, &mut decoder, &mut ctx.out)?;
        } else if sub == ELEM_INJECTDEBUG.get_id() {
            decoder.skip_element()?;
            ctx.out.skipped.push("<injectdebug> payloads".to_string());
        } else {
            return Err(UnlaceError::lowlevel("XML error restoring architecture"));
        }
    }
    decoder.close_element(save)?;
    Ok(ctx.out)
}

/// `Architecture::decodeFlowOverride` (architecture.cc:452). A `<flow>` is kept by
/// function name for the console to re-seed; a `<calldest>` names a destination
/// override that the console does not carry yet, so it is reported as skipped.
fn decode_flow_overrides(
    arch: &Architecture,
    decoder: &mut dyn Decoder,
    out: &mut RestoredDb,
) -> UnlaceResult<()> {
    let list = decoder.open_element_id(&ELEM_FLOWOVERRIDELIST)?;
    loop {
        let sub = decoder.peek_element()?;
        if sub == 0 {
            break;
        }
        if sub == ELEM_FLOW.get_id() {
            let elem = decoder.open_element()?;
            let flow = decoder.read_string_id(&ATTRIB_TYPE)?;
            let func = Address::decode(decoder)?;
            let over = Address::decode(decoder)?;
            decoder.close_element(elem)?;
            if let Some((sid, _)) = arch.symboltab.find_function_across_scopes(&func) {
                let name = arch.symboltab.symbol(sid).get_name().to_string();
                out.flow_overrides
                    .push((name, over, Override::string_to_type(&flow)));
            }
        } else if sub == ELEM_CALLDEST.get_id() {
            decoder.skip_element()?;
            out.skipped.push("<calldest> flow overrides".to_string());
        } else {
            return Err(UnlaceError::lowlevel("XML error restoring architecture"));
        }
    }
    decoder.close_element(list)?;
    Ok(())
}
