//! Project icons. Projects store SF Symbol names (as the Mac app does) or a single emoji; each SF
//! name maps to an embedded Lucide icon, decoded once and cached.

use std::cell::RefCell;
use std::collections::HashMap;

use slint::Image;

include!(concat!(env!("OUT_DIR"), "/project_icons.rs"));

/// The icon new projects get, as the core names it.
pub const DEFAULT_ICON: &str = "folder";

thread_local! {
    static CACHE: RefCell<HashMap<&'static str, Image>> = RefCell::new(HashMap::new());
}

fn entry(name: &str) -> &'static (&'static str, &'static str, &'static [u8]) {
    // Outline names from older projects ("folder", "star") find their filled twin; unknown names a folder.
    PROJECT_ICONS
        .iter()
        .find(|(sf, _, _)| *sf == name)
        .or_else(|| PROJECT_ICONS.iter().find(|(sf, _, _)| sf.strip_suffix(".fill") == Some(name)))
        .or_else(|| PROJECT_ICONS.iter().find(|(_, lucide, _)| *lucide == name))
        .unwrap_or_else(|| PROJECT_ICONS.iter().find(|(sf, _, _)| *sf == "folder.fill").expect("folder icon"))
}

pub fn image(name: &str) -> Image {
    let (sf, _, svg) = entry(name);
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .entry(sf)
            .or_insert_with(|| Image::load_from_svg_data(svg).unwrap_or_default())
            .clone()
    })
}

/// The SF name the picker should show as chosen for a stored icon.
pub fn canonical(name: &str) -> &'static str {
    entry(name).0
}

/// Every icon the picker offers, by SF name.
pub fn all() -> impl Iterator<Item = &'static str> {
    PROJECT_ICONS.iter().map(|(sf, _, _)| *sf)
}

/// A project icon is an SF Symbol name or a single emoji.
pub fn is_emoji(icon: &str) -> bool {
    icon.chars().next().is_some_and(|c| !c.is_ascii())
}
