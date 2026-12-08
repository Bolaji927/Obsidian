//! Keyboard shortcuts: what each action is bound to by default, the ones changed in Settings ›
//! Shortcuts, and finding the action for a key press. A binding is written `Ctrl+Shift+E`
//! (modifiers in the order Ctrl, Alt, Shift, then the key) and shown as `Ctrl Shift E`.

use std::collections::HashMap;

pub struct Action {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub defaults: &'static [&'static str],
}

const fn action(
    id: &'static str,
    label: &'static str,
    group: &'static str,
    defaults: &'static [&'static str],
) -> Action {
    Action { id, label, group, defaults }
}

/// Every action that can have a shortcut, in the order Settings lists them.
pub const ACTIONS: &[Action] = &[
    action("search", "Search and commands", "General", &["Ctrl+K"]),
    action("new-task", "New work item", "General", &["Ctrl+N"]),
    action("undo", "Undo", "General", &["Ctrl+Z"]),
    action("redo", "Redo", "General", &["Ctrl+Y", "Ctrl+Shift+Z"]),
    action("settings", "Settings", "General", &["Ctrl+,"]),
    action("home", "Home", "Go to", &["Ctrl+0"]),
    action("today", "Today", "Go to", &["Ctrl+T"]),
    action("calendar", "Calendar", "Go to", &["Ctrl+L"]),
    action("next-project", "Next project", "Go to", &["Ctrl+Alt+Right"]),
    action("previous-project", "Previous project", "Go to", &["Ctrl+Alt+Left"]),
    action("timer", "Start or stop the timer", "Work item", &["Ctrl+."]),
    action("plan-today", "Add to today, or take off", "Work item", &["Ctrl+D"]),
    action("done", "Mark done", "Work item", &["Ctrl+Enter"]),
    action("next-lane", "Move to the next lane", "Work item", &["Ctrl+]"]),
    action("previous-lane", "Move to the previous lane", "Work item", &["Ctrl+["]),
    action("rename", "Rename", "Work item", &["Ctrl+Shift+R"]),
    action("add-to-calendar", "Add to calendar (.ics)", "Work item", &["Ctrl+Shift+C"]),
    action("sidebar", "Show or hide the sidebar", "View", &["Ctrl+S", "Ctrl+\\"]),
    action("page-frame", "Page frame on or off", "View", &["Ctrl+Alt+F"]),
    action("theme", "Edit project theme", "View", &["Ctrl+Shift+T"]),
    action("export-project", "Export the project as JSON", "Data", &["Ctrl+Alt+E"]),
    action("markdown", "Export as Markdown", "Data", &["Ctrl+Alt+M"]),
    action("export-all", "Export everything as JSON", "Data", &["Ctrl+Shift+E"]),
    action("import", "Import from JSON", "Data", &["Ctrl+Shift+I"]),
];

/// Shortcuts that can't be changed, listed below the others.
pub const FIXED: &[(&str, &str)] = &[("Go to project 1 to 9", "Ctrl 1 … 9"), ("Close the panel or cancel", "Esc")];

pub fn find(id: &str) -> Option<&'static Action> {
    ACTIONS.iter().find(|a| a.id == id)
}

/// The bindings of an action: the changed ones from settings, else its defaults.
pub fn bindings(changed: &HashMap<String, Vec<String>>, id: &str) -> Vec<String> {
    match changed.get(id) {
        Some(list) => list.clone(),
        None => find(id).map(|a| a.defaults.iter().map(|b| b.to_string()).collect()).unwrap_or_default(),
    }
}

/// How bindings read on screen: `Ctrl Shift E`, several joined by "or".
pub fn display(bindings: &[String]) -> String {
    bindings.iter().map(|b| show(b)).collect::<Vec<_>>().join(" or ")
}

pub fn show(binding: &str) -> String {
    let (mods, key) = split(binding);
    let mut words: Vec<&str> = mods;
    words.push(key);
    words.join(" ")
}

/// The modifiers and the key of a binding. The key may itself be `+`.
fn split(binding: &str) -> (Vec<&str>, &str) {
    let (head, key) = match binding.strip_suffix("++") {
        Some(head) => (head, "+"),
        None => match binding.rfind('+') {
            Some(at) => (&binding[..at], &binding[at + 1..]),
            None => ("", binding),
        },
    };
    (head.split('+').filter(|m| !m.is_empty()).collect(), key)
}

/// The key's name for the text of a key press: letters in capitals, named keys by name.
/// None for a modifier on its own or a key with no name.
pub fn key_name(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    // Slint's key codes: control characters for the keys below Space, the private-use area for
    // arrows, function keys and the rest.
    let name = match c as u32 {
        0x0a | 0x0d => "Enter",
        0x08 => "Backspace",
        0x09 => "Tab",
        0x20 => "Space",
        0x7f => "Delete",
        0xF700 => "Up",
        0xF701 => "Down",
        0xF702 => "Left",
        0xF703 => "Right",
        0xF704..=0xF70F => return Some(format!("F{}", c as u32 - 0xF704 + 1)),
        0xF727 => "Insert",
        0xF729 => "Home",
        0xF72B => "End",
        0xF72C => "PageUp",
        0xF72D => "PageDown",
        _ if c.is_control() || ('\u{E000}'..='\u{F8FF}').contains(&c) => return None,
        _ => return Some(c.to_uppercase().to_string()),
    };
    Some(name.into())
}

/// The binding for a key press, if the key has a name.
pub fn binding_of(text: &str, control: bool, alt: bool, shift: bool) -> Option<String> {
    let key = key_name(text)?;
    let mut parts = Vec::new();
    if control {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    // Shift changes punctuation itself (Shift , is <), so it counts only for letters and named keys.
    let letter_or_named = key.chars().count() > 1 || key.chars().all(|c| c.is_alphabetic());
    if shift && letter_or_named {
        parts.push("Shift");
    }
    let mut binding = parts.join("+");
    if !binding.is_empty() {
        binding.push('+');
    }
    binding.push_str(&key);
    Some(binding)
}

/// The action a key press runs, if any.
pub fn action_for(
    changed: &HashMap<String, Vec<String>>,
    text: &str,
    control: bool,
    alt: bool,
    shift: bool,
) -> Option<&'static str> {
    let binding = binding_of(text, control, alt, shift)?;
    ACTIONS.iter().find(|a| bindings(changed, a.id).contains(&binding)).map(|a| a.id)
}

/// What happened when a key press was recorded for an action.
#[derive(Debug, PartialEq)]
pub enum Recorded {
    /// The action now has this binding, which it took from another action (if any).
    Set { binding: String, taken_from: Option<&'static str> },
    /// The key can't be used, and why.
    Refused(String),
}

/// Binds an action to a key press, in place of its bindings. A binding another action had moves.
pub fn record(
    changed: &mut HashMap<String, Vec<String>>,
    id: &str,
    text: &str,
    control: bool,
    alt: bool,
    shift: bool,
) -> Recorded {
    if find(id).is_none() {
        return Recorded::Refused("There's no such action.".into());
    }
    let Some(binding) = binding_of(text, control, alt, shift) else {
        return Recorded::Refused("That key can't be used for a shortcut.".into());
    };
    let function_key = binding.rsplit('+').next().is_some_and(|k| k.len() > 1 && k.starts_with('F'));
    if !control && !alt && !function_key {
        return Recorded::Refused("Hold Ctrl or Alt with the key, so typing never sets it off.".into());
    }
    if control && !alt && !shift && binding.len() == 6 && binding.as_bytes()[5].is_ascii_digit() && binding != "Ctrl+0"
    {
        return Recorded::Refused(format!("{} goes to a project and can't be changed.", show(&binding)));
    }
    let mut taken_from = None;
    for other in ACTIONS.iter().filter(|a| a.id != id) {
        let mut list = bindings(changed, other.id);
        if list.contains(&binding) {
            list.retain(|b| *b != binding);
            set(changed, other.id, list);
            taken_from = Some(other.id);
        }
    }
    set(changed, id, vec![binding.clone()]);
    Recorded::Set { binding, taken_from }
}

/// Sets an action's bindings, keeping only what differs from its defaults.
pub fn set(changed: &mut HashMap<String, Vec<String>>, id: &str, list: Vec<String>) {
    let defaults: Vec<String> =
        find(id).map(|a| a.defaults.iter().map(|b| b.to_string()).collect()).unwrap_or_default();
    if list == defaults {
        changed.remove(id);
    } else {
        changed.insert(id.to_string(), list);
    }
}

/// Puts one action back to its defaults. A default another action took moves back here.
pub fn reset(changed: &mut HashMap<String, Vec<String>>, id: &str) {
    let Some(action) = find(id) else { return };
    changed.remove(id);
    for binding in action.defaults {
        for other in ACTIONS.iter().filter(|a| a.id != id) {
            let mut list = bindings(changed, other.id);
            if list.iter().any(|b| b == binding) {
                list.retain(|b| b != binding);
                set(changed, other.id, list);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_presses_find_their_action() {
        let changed = HashMap::new();
        assert_eq!(action_for(&changed, "k", true, false, false), Some("search"));
        assert_eq!(action_for(&changed, "Z", true, false, true), Some("redo"));
        assert_eq!(action_for(&changed, "z", true, false, false), Some("undo"));
        assert_eq!(action_for(&changed, "\\", true, false, false), Some("sidebar"));
        assert_eq!(
            action_for(&changed, &char::from(slint::platform::Key::RightArrow).to_string(), true, true, false),
            Some("next-project")
        );
        assert_eq!(action_for(&changed, "\n", true, false, false), Some("done"));
        assert_eq!(action_for(&changed, "k", false, false, false), None);
    }

    #[test]
    fn recording_moves_a_binding_and_reset_brings_it_back() {
        let mut changed = HashMap::new();
        let r = record(&mut changed, "new-task", "k", true, false, false);
        assert_eq!(r, Recorded::Set { binding: "Ctrl+K".into(), taken_from: Some("search") });
        assert_eq!(action_for(&changed, "k", true, false, false), Some("new-task"));
        assert_eq!(action_for(&changed, "n", true, false, false), None);
        assert!(bindings(&changed, "search").is_empty());
        assert_eq!(display(&bindings(&changed, "redo")), "Ctrl Y or Ctrl Shift Z");

        reset(&mut changed, "search");
        assert_eq!(action_for(&changed, "k", true, false, false), Some("search"));
        assert!(bindings(&changed, "new-task").is_empty());
        reset(&mut changed, "new-task");
        assert!(changed.is_empty());
    }

    #[test]
    fn some_keys_are_refused() {
        let mut changed = HashMap::new();
        assert!(matches!(record(&mut changed, "today", "t", false, false, false), Recorded::Refused(_)));
        assert!(matches!(record(&mut changed, "today", "3", true, false, false), Recorded::Refused(_)));
        assert!(matches!(record(&mut changed, "nope", "t", true, false, false), Recorded::Refused(_)));
        assert_eq!(
            record(&mut changed, "today", "F5", false, false, false),
            Recorded::Refused("That key can't be used for a shortcut.".into())
        );
        let f5 = char::from(slint::platform::Key::F5).to_string();
        assert!(matches!(record(&mut changed, "today", &f5, false, false, false), Recorded::Set { .. }));
        assert!(changed.is_empty() || changed.contains_key("today"));
    }

    #[test]
    fn bindings_read_well() {
        assert_eq!(show("Ctrl+Shift+E"), "Ctrl Shift E");
        assert_eq!(show("Ctrl++"), "Ctrl +");
        assert_eq!(binding_of("+", true, false, true).as_deref(), Some("Ctrl++"));
        assert_eq!(binding_of("<", true, false, true).as_deref(), Some("Ctrl+<"));
    }
}
