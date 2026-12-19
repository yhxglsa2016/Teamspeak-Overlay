pub mod engine;
mod multi;
pub mod scripts;

#[cfg(test)]
mod tests;

pub const MOCK_STATE_EVENT: &str = "mock://state";

pub use engine::{
    run_script_deterministically, run_script_deterministically_for, MockAction, MockEngine,
    MockError, MockRunTrace, MockRuntimeState, RandomSimulator, XorShift64,
};
pub use scripts::{
    member_id_at, preset_members, roster_nickname, script_definition, script_definition_for,
    script_infos, script_initial_members, script_initial_members_for, MockPreset,
    MockScriptDefinition, MockScriptId, MockScriptInfo, MockScriptStep, MockStepOp,
    MAX_MAX_VISIBLE_USERS, MIN_MAX_VISIBLE_USERS,
};
