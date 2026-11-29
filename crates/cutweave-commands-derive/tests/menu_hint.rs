// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2H.04b: `#[command(menu = "...")]` reaches the registry entry and the catalog, a command
//! without it keeps the catalog entry it always had, and two commands cannot share a slot.

#![allow(clippy::unwrap_used)]

use cutweave_commands::{
    CmdError, Described, EngineCommand, Registry, RegistryError, command, commands_catalog, wire,
};

/// Empty result.
#[wire]
#[derive(Default)]
pub struct Done {}

/// What the engine context stands for in these tests.
#[derive(Debug, Default)]
pub struct Ctx;

/// Lists in the Clip menu.
#[command(
    name = "edit.menu_a",
    summary = "A command a menu lists",
    engine,
    undoable = false,
    menu = "Clip/Split",
    mcp = "catalog",
    annotations(destructive = false)
)]
pub struct Listed {}

/// Lists nowhere.
#[command(
    name = "edit.menu_b",
    summary = "A command no menu lists",
    engine,
    undoable = false,
    mcp = "catalog",
    annotations(destructive = false)
)]
pub struct Unlisted {}

/// Wants the slot `Listed` has.
#[command(
    name = "edit.menu_c",
    summary = "A command that takes a taken slot",
    engine,
    undoable = false,
    menu = "Clip/Split",
    mcp = "catalog",
    annotations(destructive = false)
)]
pub struct Rival {}

macro_rules! run_nothing {
    ($($t:ty),*) => {$(
        impl EngineCommand for $t {
            type Context = Ctx;
            type Output = Done;
            fn run(&self, _ctx: &mut Ctx) -> Result<Done, CmdError> {
                Ok(Done {})
            }
        }
    )*};
}
run_nothing!(Listed, Unlisted, Rival);

#[test]
fn the_attribute_sets_the_menu_of_the_entry() {
    assert_eq!(<Listed as Described>::MENU, Some("Clip/Split"));
    assert_eq!(<Unlisted as Described>::MENU, None);
}

#[test]
fn the_catalog_carries_the_menu_only_where_there_is_one() {
    let mut registry = Registry::new();
    registry.register::<Listed>().unwrap();
    registry.register::<Unlisted>().unwrap();
    let catalog = commands_catalog(&registry);
    let entries = catalog["commands"].as_array().unwrap();
    let find = |name: &str| entries.iter().find(|e| e["name"] == name).unwrap();
    assert_eq!(find("edit.menu_a")["menu"], "Clip/Split");
    // A command that declares none has no key at all, so existing entries do not change.
    assert!(find("edit.menu_b").get("menu").is_none());
}

#[test]
fn two_commands_cannot_share_a_menu_slot() {
    let mut registry = Registry::new();
    registry.register::<Listed>().unwrap();
    let err = registry.register::<Rival>().unwrap_err();
    assert!(
        matches!(&err, RegistryError::InvalidMenu { name, reason }
            if name == "edit.menu_c" && reason.contains("edit.menu_a")),
        "{err}"
    );
}
