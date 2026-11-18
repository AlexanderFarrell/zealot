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
    let zealot = lua.create_table()?;

    let tz = clock::resolve_timezone(&services, account_id);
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
