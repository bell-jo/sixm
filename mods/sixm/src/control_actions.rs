//! The game's control actions a resource may keep from the game
//! (`input.block`), by the names scripts use.
//!
//! This is the one place the names meet the game's action ids. In this title
//! an action is a 32-bit hash of its `INPUT_` name, the same name hash
//! `script_markers::joaat` computes (`INPUT_AIM` is `0xF84FA74F`, which the mod
//! already uses as `game_prompt::FOCUS`). So the table holds the names and the
//! ids are worked out from them. None of the actions but `aim` has been seen
//! working here yet: a wrong one does nothing, it breaks nothing. Each row is
//! checked in the game before the name is kept (the `proven` column).

/// `(script name, the game's `INPUT_` name, proven in the game)`.
const ACTIONS: &[(&str, &str, bool)] = &[
    ("attack", "INPUT_ATTACK", false),
    ("aim", "INPUT_AIM", false),
    ("punch", "INPUT_MELEE_ATTACK", false),
    ("grapple", "INPUT_MELEE_GRAPPLE", false),
    ("wheel", "INPUT_OPEN_WHEEL_MENU", false),
    ("jump", "INPUT_JUMP", false),
    ("enter", "INPUT_ENTER", false),
];

/// The control group the game's player input reads: the first argument of
/// `DISABLE_CONTROL_ACTION`. Not yet seen in the game either.
pub(crate) const PLAYER: i32 = 0;

/// The action a script name stands for; the name is not case sensitive.
pub(crate) fn action(name: &str) -> Option<u32> {
    let name = name.to_ascii_lowercase();
    ACTIONS
        .iter()
        .find(|(n, ..)| *n == name)
        .map(|&(_, input, _)| crate::script_markers::joaat(input))
}

/// The names `input.block` takes, for the error message.
pub(crate) fn names() -> String {
    ACTIONS
        .iter()
        .map(|(n, ..)| *n)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_ids_are_each_used_once() {
        for (i, (name, input, _)) in ACTIONS.iter().enumerate() {
            assert!(
                ACTIONS[i + 1..]
                    .iter()
                    .all(|(n, x, _)| n != name && x != input),
                "{name} twice"
            );
            assert_eq!(*name, name.to_ascii_lowercase());
        }
    }

    #[test]
    fn each_name_is_pinned_to_its_action_id() {
        let pinned: [(&str, u32); 7] = [
            ("attack", 0x07CE_1E61),
            ("aim", 0xF84F_A74F),
            ("punch", 0xB2F3_77E8),
            ("grapple", 0x2277_FAE9),
            ("wheel", 0xAC4B_D4F1),
            ("jump", 0xD9D0_E1C0),
            ("enter", 0xCEFD_9220),
        ];
        assert_eq!(pinned.len(), ACTIONS.len());
        for (name, id) in pinned {
            assert_eq!(action(name), Some(id), "{name}");
        }
    }

    #[test]
    fn a_name_finds_its_action_in_any_case_and_a_wrong_one_none() {
        assert_eq!(action("Aim"), Some(crate::game_prompt::FOCUS));
        assert_eq!(action("ATTACK"), action("attack"));
        assert_eq!(action("menu"), None);
    }
}
