//! (unlace) The `lua` option: load a Lua `luac` chunk through its flat image
//! (`unlace_analysis::loadimage_lua`) instead of its existing route.
//!
//! Off by default. The choice is made inside `load file`, so it is a load-time
//! option ([`crate::loadoptions`]): a load in progress reads it from its scope,
//! and outside a scope the environment is read once at entry.

use unlace_base::error::UnlaceResult;

/// Environment fallback, read only outside a load scope. Absent means off.
pub const LUA_ENV: &str = "UNLACE_LUA";

/// Whether a Lua chunk loads through the Lua image for the load in progress.
pub fn lua_enabled() -> bool {
    crate::loadoptions::scoped(|o| o.lua).unwrap_or_else(crate::loadoptions::env::lua)
}

/// The confirmation of `option lua VALUE`, or its parse error.
pub fn lua_message(value: &str) -> UnlaceResult<String> {
    crate::options::on_or_off(value).map(|on| {
        format!(
            "Lua chunks load {}",
            if on {
                "through the Lua image"
            } else {
                "on their existing route"
            }
        )
    })
}
