pub mod clock;
pub mod comments;
pub mod habits;
pub mod items;
pub mod statistics;
pub mod time_blocks;
pub mod types;
pub mod utils;

use std::sync::{Arc, Mutex};

use mlua::Lua;
use zealot_app::{ports::rule_runner::RuleContext, services::ZealotServices};
use zealot_domain::common::id::Id;

pub fn setup_zealot_globals(
    lua: &Lua,
    context: &RuleContext,
    services: Arc<ZealotServices>,
    account_id: Id,
    output_buf: Arc<Mutex<Vec<String>>>,
) -> mlua::Result<()> {
    setup_zealot_globals_as(lua, context, services, account_id, account_id, output_buf)
}

/// Like [`setup_zealot_globals`], but the script reads and writes as
/// `account_id` (a rule runs as its scope's rules user) while its clock uses
/// `clock_account`'s timezone (the rule's creator; a rules user has no
/// settings).
pub fn setup_zealot_globals_as(
    lua: &Lua,
    context: &RuleContext,
    services: Arc<ZealotServices>,
    account_id: Id,
    clock_account: Id,
    output_buf: Arc<Mutex<Vec<String>>>,
) -> mlua::Result<()> {
    let zealot = lua.create_table()?;

    let tz = clock::resolve_timezone(&services, clock_account);
    items::register(&zealot, lua, services.clone(), account_id)?;
    comments::register(&zealot, lua, services.clone(), account_id)?;
    statistics::register(&zealot, lua, services.clone(), account_id)?;
    habits::register(&zealot, lua, services.clone(), account_id, tz)?;
    time_blocks::register(&zealot, lua, services.clone(), account_id)?;
    types::register(&zealot, lua, services.clone(), account_id)?;
    utils::register(&zealot, lua, context, account_id, output_buf)?;
    let now = match context {
        RuleContext::Event(event) => {
            chrono::DateTime::from_timestamp_millis(event.edited_at()).unwrap_or_else(chrono::Utc::now)
        }
        _ => chrono::Utc::now(),
    };
    clock::register(&zealot, lua, tz, now)?;

    lua.globals().set("zealot", zealot)?;
    Ok(())
}
